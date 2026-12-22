pub mod control;
pub mod grill;
pub mod rsdd;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent::{self, AgentCli, AgentEnv, SessionRequest};
use crate::config::{Config, Layout};
use crate::freeze::{self, Freeze};
use crate::task::{self, Manifest, RunRecord, RunState, TASK_TEXT, VARIANTS, VariantRuns};
use crate::util::{TOOL_VERSION, now, read_json, seal_dir, sha256_file, write_json, write_raw};
use crate::worktree;

pub const ROOT_ENV: &str = "RSDD_EVAL_ROOT";
pub const RUN_FILE: &str = "run.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HumanChoice {
    Continue,
    Abort,
}

pub struct RunOptions<'a> {
    pub task: &'a str,
    pub variant: &'a str,
    pub agent: Option<&'a str>,
    pub out_of_order: bool,
    pub retry: bool,
    pub human: Option<HumanChoice>,
}

pub struct Context<'a> {
    pub layout: &'a Layout,
    pub freeze: &'a Freeze,
    pub manifest: &'a Manifest,
    pub variant: &'a str,
    pub agent: &'a dyn AgentCli,
    pub worktree: PathBuf,
    pub raw: PathBuf,
    pub deny: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunFile {
    pub schema: u32,
    pub task: String,
    pub variant: String,
    pub attempt: u32,
    pub state: RunState,
    pub position: usize,
    pub out_of_order: bool,
    pub base_commit: String,
    pub worktree: PathBuf,
    pub tool: ToolRecord,
    pub agent: AgentRecord,
    pub model: String,
    pub effort: Option<String>,
    pub deny: Vec<PathBuf>,
    pub sessions: Vec<SessionRecord>,
    pub violations: Vec<String>,
    #[serde(default)]
    pub raw_files: Vec<FileRecord>,
    #[serde(default)]
    pub pending: Option<Pending>,
    #[serde(default)]
    pub human: Vec<HumanAction>,
    #[serde(default)]
    pub failure: Option<String>,
    pub started_at: String,
    pub ended_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolRecord {
    pub version: String,
    pub rsdd_commit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRecord {
    pub name: String,
    pub version: String,
    pub bin: String,
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub role: String,
    pub id: String,
    pub mode: String,
    pub cwd: PathBuf,
    pub readable_dirs: Vec<PathBuf>,
    pub prompt: FileRecord,
    pub output: FileRecord,
    pub transcript: Option<FileRecord>,
    pub stdout: Option<FileRecord>,
    pub stderr: Option<FileRecord>,
    pub notes: Vec<String>,
    pub started_at: String,
    pub ended_at: String,
    pub exit_code: Option<i32>,
    pub is_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    pub file: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub kind: String,
    pub details: Vec<String>,
    pub since: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanAction {
    pub action: String,
    pub about: String,
    pub at: String,
}

#[derive(Default)]
pub struct Outcome {
    pub sessions: Vec<SessionRecord>,
    pub violations: Vec<String>,
    pub files: Vec<FileRecord>,
    pub pending: Option<Pending>,
    pub failure: Option<String>,
}

impl Outcome {
    pub fn add(&mut self, run: SessionRun) {
        self.files.extend(run.files);
        self.sessions.push(run.record);
    }
}

pub struct OpenAgent {
    pub adapter: Box<dyn AgentCli>,
    pub record: AgentRecord,
}

pub fn open_agent(config: &Config, freeze: &Freeze, requested: Option<&str>) -> Result<OpenAgent> {
    let name = requested.unwrap_or(&freeze.agent.name);
    if name != freeze.agent.name {
        bail!(
            "the frozen agent CLI is `{}`; `{name}` cannot be used in this evaluation",
            freeze.agent.name
        );
    }
    let settings = config.agent_settings(name);
    let adapter = agent::adapter(name, &settings)?;
    let version = adapter.version()?;
    if version != freeze.agent.version {
        bail!(
            "agent CLI version changed since freeze: frozen `{}`, now `{version}`",
            freeze.agent.version
        );
    }
    let record = AgentRecord {
        name: adapter.name().to_string(),
        version,
        bin: adapter.bin().to_string(),
        provider: settings.provider,
    };
    Ok(OpenAgent { adapter, record })
}

pub fn deny_list(
    layout: &Layout,
    freeze: &Freeze,
    manifest: &Manifest,
    own: Option<&str>,
) -> Vec<PathBuf> {
    let mut deny = vec![layout.root.clone(), freeze.rsdd_repo.clone()];
    deny.extend(manifest.source.repo.clone());
    deny.extend(
        VARIANTS
            .iter()
            .filter(|v| Some(**v) != own)
            .map(|v| layout.worktree(&manifest.id, v)),
    );
    deny.dedup();
    deny
}

pub fn run(layout: &Layout, config: &Config, opts: RunOptions) -> Result<RunFile> {
    task::validate_variant(opts.variant)?;
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let manifest = Manifest::load(layout, opts.task)?;
    if let Some(choice) = opts.human {
        return resolve(layout, config, &freeze, manifest, &opts, choice);
    }
    start(layout, config, &freeze, manifest, &opts)
}

fn start(
    layout: &Layout,
    config: &Config,
    freeze: &Freeze,
    mut manifest: Manifest,
    opts: &RunOptions,
) -> Result<RunFile> {
    let previous = manifest.current_run(opts.variant).cloned();
    match (&previous, opts.retry) {
        (Some(record), _) if record.state == RunState::Done => bail!(
            "variant {} of task {} has already run; raw outputs are never overwritten",
            opts.variant,
            manifest.id
        ),
        (Some(record), _) if record.state == RunState::NeedsHuman => bail!(
            "variant {} of task {} is waiting for the human (attempt {}); pass --continue or --abort",
            opts.variant,
            manifest.id,
            record.attempt
        ),
        (Some(record), false) => {
            let state = match record.state {
                RunState::Running => "was started and did not finish",
                _ => "failed",
            };
            bail!(
                "variant {} of task {} {state} (attempt {}); pass --retry to run it again as a new attempt, the old attempt's raw files are kept",
                opts.variant,
                manifest.id,
                record.attempt
            );
        }
        (None, true) => bail!(
            "variant {} of task {} has not run yet; there is nothing to retry",
            opts.variant,
            manifest.id
        ),
        _ => {}
    }
    let attempt = previous.as_ref().map_or(1, |r| r.attempt + 1);
    let expected = manifest.next_variant().map(str::to_string);
    let out_of_order = expected.as_deref() != Some(opts.variant);
    if out_of_order && !opts.out_of_order {
        bail!(
            "the recorded order for task {} is {}; the next variant is {}, not {} (pass --out-of-order to override; it is recorded)",
            manifest.id,
            manifest.variant_order.join(" "),
            expected.as_deref().unwrap_or("none"),
            opts.variant
        );
    }

    let agent = open_agent(config, freeze, opts.agent)?;
    layout.refuse_root_inside(manifest.source.repo()?, "target repository")?;
    layout.refuse_root_inside(&freeze.rsdd_repo, "RSDD repository")?;
    manifest.verify_files(layout, &[TASK_TEXT])?;
    if opts.variant == grill::VARIANT {
        grill::check_skills(freeze)?;
    }

    let worktree_path = layout.worktree(&manifest.id, opts.variant);
    worktree::ensure(
        manifest.source.repo()?,
        &worktree_path,
        manifest.source.base()?,
    )?;
    let deny = deny_list(layout, freeze, &manifest, Some(opts.variant));

    let task_dir = layout.task_dir(&manifest.id);
    if let Some(record) = &previous {
        // An interrupted attempt never reached seal_dir; seal it now so its raw
        // files stay as they are.
        let old_raw = task_dir.join(&record.dir).join("raw");
        if old_raw.is_dir() {
            seal_dir(&old_raw)?;
        }
    }
    let rel_dir = task::attempt_dir(opts.variant, attempt);
    let run_dir = task_dir.join(&rel_dir);
    let raw = run_dir.join("raw");
    if raw.exists() {
        bail!(
            "{} already exists; raw outputs are never overwritten",
            raw.display()
        );
    }
    fs::create_dir_all(&raw).with_context(|| format!("cannot create {}", raw.display()))?;

    let started_at = now();
    let position = manifest.actual_order.len() + 1;
    manifest.actual_order.push(opts.variant.to_string());
    manifest
        .runs
        .entry(opts.variant.to_string())
        .or_default()
        .attempts
        .push(RunRecord {
            attempt,
            dir: rel_dir.clone(),
            state: RunState::Running,
            position,
            out_of_order,
            started_at: Some(started_at.clone()),
            ended_at: None,
        });
    manifest.save(layout)?;

    let run_file = RunFile {
        schema: 1,
        task: manifest.id.clone(),
        variant: opts.variant.to_string(),
        attempt,
        state: RunState::Running,
        position,
        out_of_order,
        base_commit: manifest.source.base()?.to_string(),
        worktree: worktree_path.clone(),
        tool: ToolRecord {
            version: TOOL_VERSION.to_string(),
            rsdd_commit: freeze.rsdd_commit.clone(),
        },
        agent: agent.record.clone(),
        model: freeze.model.clone(),
        effort: freeze.effort.clone(),
        deny: deny.clone(),
        sessions: Vec::new(),
        violations: Vec::new(),
        raw_files: Vec::new(),
        pending: None,
        human: Vec::new(),
        failure: None,
        started_at,
        ended_at: String::new(),
    };
    let ctx = Context {
        layout,
        freeze,
        manifest: &manifest,
        variant: opts.variant,
        agent: agent.adapter.as_ref(),
        worktree: worktree_path,
        raw: raw.clone(),
        deny,
    };
    let outcome = match opts.variant {
        control::VARIANT => control::run(&ctx),
        grill::VARIANT => grill::run(&ctx),
        rsdd::VARIANT => rsdd::run(&ctx),
        other => bail!("unknown variant `{other}`"),
    };
    finish(layout, &mut manifest, &run_dir, run_file, outcome)
}

fn resolve(
    layout: &Layout,
    config: &Config,
    freeze: &Freeze,
    mut manifest: Manifest,
    opts: &RunOptions,
    choice: HumanChoice,
) -> Result<RunFile> {
    if opts.retry {
        bail!("--retry cannot be combined with --continue or --abort");
    }
    let record = manifest
        .current_run(opts.variant)
        .cloned()
        .filter(|r| r.state == RunState::NeedsHuman)
        .with_context(|| {
            format!(
                "variant {} of task {} is not waiting for the human; there is nothing to continue or abort",
                opts.variant, manifest.id
            )
        })?;
    let task_dir = layout.task_dir(&manifest.id);
    let run_dir = task_dir.join(&record.dir);
    let raw = run_dir.join("raw");
    let mut run_file: RunFile = read_json(&run_dir.join(RUN_FILE))?;
    for file in &run_file.raw_files {
        if sha256_file(&raw.join(&file.file))? != file.sha256 {
            bail!(
                "{}/raw/{} changed since it was recorded; raw files must not be edited",
                record.dir,
                file.file
            );
        }
    }
    let pending = run_file
        .pending
        .take()
        .context("run.json records no pending question for the human")?;
    let action = match choice {
        HumanChoice::Continue => "continue",
        HumanChoice::Abort => "abort",
    };
    run_file.human.push(HumanAction {
        action: action.to_string(),
        about: pending.kind.clone(),
        at: now(),
    });

    let outcome = match choice {
        HumanChoice::Abort => Ok(Outcome {
            failure: Some(format!("aborted by the human after `{}`", pending.kind)),
            ..Outcome::default()
        }),
        HumanChoice::Continue => {
            let agent = open_agent(config, freeze, opts.agent)?;
            if agent.record.name != run_file.agent.name {
                bail!(
                    "the run started with agent CLI `{}`; it cannot continue with `{}`",
                    run_file.agent.name,
                    agent.record.name
                );
            }
            manifest.verify_files(layout, &[TASK_TEXT])?;
            let ctx = Context {
                layout,
                freeze,
                manifest: &manifest,
                variant: opts.variant,
                agent: agent.adapter.as_ref(),
                worktree: run_file.worktree.clone(),
                raw: raw.clone(),
                deny: run_file.deny.clone(),
            };
            match opts.variant {
                rsdd::VARIANT => {
                    rsdd::check_resume(&ctx, &pending)?;
                    rsdd::resume(&ctx)
                }
                other => bail!("variant `{other}` never waits for the human"),
            }
        }
    };
    finish(layout, &mut manifest, &run_dir, run_file, outcome)
}

fn finish(
    layout: &Layout,
    manifest: &mut Manifest,
    run_dir: &Path,
    mut run_file: RunFile,
    outcome: Result<Outcome>,
) -> Result<RunFile> {
    let raw = run_dir.join("raw");
    let ended_at = now();
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            seal_dir(&raw)?;
            let record = current_record(manifest, &run_file.variant);
            record.state = RunState::Failed;
            record.ended_at = Some(ended_at);
            manifest.save(layout)?;
            return Err(error);
        }
    };
    run_file.sessions.extend(outcome.sessions);
    run_file.violations.extend(outcome.violations);
    run_file.raw_files.extend(outcome.files);
    run_file.ended_at = ended_at.clone();
    run_file.failure = outcome.failure.or(run_file.failure);
    run_file.state = if outcome.pending.is_some() {
        RunState::NeedsHuman
    } else if run_file.failure.is_some() || run_file.sessions.iter().any(|s| s.is_error) {
        RunState::Failed
    } else {
        RunState::Done
    };
    run_file.pending = outcome.pending;
    if run_file.state != RunState::NeedsHuman {
        seal_dir(&raw)?;
    }
    let rel_raw = format!(
        "{}/raw",
        task::attempt_dir(&run_file.variant, run_file.attempt)
    );
    for record in &run_file.raw_files {
        manifest
            .files
            .insert(format!("{rel_raw}/{}", record.file), record.sha256.clone());
    }
    write_json(&run_dir.join(RUN_FILE), &run_file)?;
    let record = current_record(manifest, &run_file.variant);
    record.state = run_file.state;
    record.ended_at = (run_file.state != RunState::NeedsHuman).then_some(ended_at);
    manifest.save(layout)?;
    Ok(run_file)
}

fn current_record<'m>(manifest: &'m mut Manifest, variant: &str) -> &'m mut RunRecord {
    manifest
        .runs
        .get_mut(variant)
        .and_then(VariantRuns::current_mut)
        .expect("run record")
}

pub fn brief_body(text: &str) -> &str {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        if line.trim_end() == "---" {
            return text[offset..].trim_start_matches('\n');
        }
    }
    text
}

pub fn render(template: &str, values: &[(&str, &str)]) -> Result<String> {
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            bail!("unterminated placeholder in prompt template");
        };
        let name = &after[..end];
        if !values.iter().any(|(known, _)| *known == name) {
            bail!("unsubstituted placeholder {{{{{name}}}}} in prompt");
        }
        rest = &after[end + 2..];
    }
    let mut text = template.to_string();
    for (name, value) in values {
        text = text.replace(&format!("{{{{{name}}}}}"), value);
    }
    Ok(text)
}

pub fn path_text(path: &Path) -> String {
    path.display().to_string()
}

pub fn fresh_staging(path: &Path) -> Result<PathBuf> {
    if path.exists() {
        fs::remove_dir_all(path).with_context(|| format!("cannot clear {}", path.display()))?;
    }
    fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    Ok(path.canonicalize()?)
}

pub fn stage_task(ctx: &Context, staging: &Path) -> Result<PathBuf> {
    let task_file = staging.join("task.md");
    let source = ctx.layout.task_dir(&ctx.manifest.id).join(TASK_TEXT);
    fs::copy(&source, &task_file).with_context(|| format!("cannot stage {}", source.display()))?;
    Ok(task_file)
}

pub enum Mode<'a> {
    Headless,
    Interactive,
    Resume {
        session_id: &'a str,
        env: &'a AgentEnv,
    },
}

impl Mode<'_> {
    fn label(&self) -> &'static str {
        match self {
            Mode::Headless => "headless",
            Mode::Interactive => "interactive",
            Mode::Resume { .. } => "resume",
        }
    }
}

pub struct SessionPlan<'a> {
    pub role: &'a str,
    pub file_suffix: Option<&'a str>,
    pub prompt: &'a str,
    pub cwd: &'a Path,
    pub staging: &'a Path,
    pub skills: &'a [PathBuf],
    pub deny: &'a [PathBuf],
    pub mode: Mode<'a>,
}

pub struct SessionRun {
    pub record: SessionRecord,
    pub files: Vec<FileRecord>,
    pub env: AgentEnv,
    pub final_text: String,
}

fn file_name(stem: &str, suffix: Option<&str>, ext: &str) -> String {
    match suffix {
        Some(suffix) => format!("{stem}.{suffix}.{ext}"),
        None => format!("{stem}.{ext}"),
    }
}

pub fn execute_session(
    agent: &dyn AgentCli,
    model: &str,
    effort: Option<&str>,
    root: &Path,
    out_dir: &Path,
    plan: SessionPlan,
) -> Result<SessionRun> {
    let root_text = root.display().to_string();
    if plan.prompt.contains(&root_text) {
        bail!(
            "the {} prompt contains the evaluation root path; refusing to start the agent",
            plan.role
        );
    }
    let mut files = Vec::new();
    let mut write = |name: String, bytes: &[u8]| -> Result<FileRecord> {
        let sha256 = write_raw(&out_dir.join(&name), bytes)?;
        let record = FileRecord { file: name, sha256 };
        files.push(record.clone());
        Ok(record)
    };
    let suffix = plan.file_suffix;
    let prompt_record = write(file_name("prompt", suffix, "md"), plan.prompt.as_bytes())?;
    let env = match &plan.mode {
        Mode::Resume { env, .. } => (*env).clone(),
        _ => agent.prepare_home(&plan.staging.join("home"), plan.skills, plan.deny)?,
    };
    let remove_env: Vec<String> = std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            let leaks = name == ROOT_ENV || value.to_string_lossy().contains(&root_text);
            leaks.then_some(name)
        })
        .collect();
    let request = SessionRequest {
        prompt: plan.prompt.to_string(),
        cwd: plan.cwd.to_path_buf(),
        readable_dirs: vec![plan.staging.to_path_buf()],
        model: model.to_string(),
        effort: effort.map(str::to_string),
        env: env.clone(),
        remove_env,
    };
    let result = match &plan.mode {
        Mode::Headless => agent.run_headless(&request)?,
        Mode::Interactive => agent.run_interactive(&request)?,
        Mode::Resume { session_id, .. } => agent.resume_headless(&request, session_id)?,
    };

    let stdout = match &result.stdout {
        Some(bytes) => Some(write(file_name("session", suffix, "stdout"), bytes)?),
        None => None,
    };
    let stderr = match &result.stderr {
        Some(bytes) => Some(write(file_name("session", suffix, "stderr"), bytes)?),
        None => None,
    };
    let transcript = match &result.native_transcript {
        Some(path) => {
            let bytes = fs::read(path)
                .with_context(|| format!("cannot read the transcript {}", path.display()))?;
            Some(write(file_name("session", suffix, "jsonl"), &bytes)?)
        }
        None => None,
    };
    let output = write(
        file_name("output", suffix, "md"),
        result.final_text.as_bytes(),
    )?;
    let mut notes = env.notes.clone();
    if transcript.is_none() {
        notes.push("the agent CLI's native transcript was not found".to_string());
    }

    Ok(SessionRun {
        record: SessionRecord {
            role: plan.role.to_string(),
            id: result.session_id,
            mode: plan.mode.label().to_string(),
            cwd: request.cwd,
            readable_dirs: request.readable_dirs,
            prompt: prompt_record,
            output,
            transcript,
            stdout,
            stderr,
            notes,
            started_at: result.started_at,
            ended_at: result.ended_at,
            exit_code: result.exit_code,
            is_error: result.is_error,
        },
        files,
        env,
        final_text: result.final_text,
    })
}

impl Context<'_> {
    pub fn staging(&self, role: &str) -> Result<PathBuf> {
        fresh_staging(&self.layout.staging(&self.manifest.id, self.variant, role))
    }

    pub fn session(&self, plan: SessionPlan) -> Result<SessionRun> {
        execute_session(
            self.agent,
            &self.freeze.model,
            self.freeze.effort.as_deref(),
            &self.layout.root,
            &self.raw,
            plan,
        )
    }
}
