//! Offline check of reviewer versions on stored diffs (`rsdd-eval offline`).
//!
//! Each reviewer version runs several times per task in a fresh session that
//! sees only the task text and the stored diff, never the reference list. A
//! separate matching session, which is told neither the reviewer version nor
//! which entries were questions, compares the reviewer's questions and its
//! "Noticed, not asked" lines with the reference list using the frozen
//! `eval/prompts/match.md`. Nothing here touches an evaluation root or its
//! `freeze.json`: the output directory records its own setup.

pub mod task_only;
pub mod two_pass;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent;
use crate::analysis::{MATCH_PROMPT, parse_matches};
use crate::config::{AgentSettings, Layout};
use crate::reference::{self, Item};
use crate::score::{Match, QuestionText, Reading};
use crate::sections::decision_section;
use crate::util::{TOOL_VERSION, canonical_dir, git, now, read_json, sha256_bytes, write_json};
use crate::variant::rsdd::{REVIEWER, REVIEWER_BRIEF, resume_prompt, review_violations};
use crate::variant::{
    Mode, SessionPlan, SessionRun, brief_body, execute_session, fresh_staging, path_text, render,
};

pub const SETUP_FILE: &str = "offline.json";
pub const REPORT_FILE: &str = "report.md";
pub const SUMMARY_FILE: &str = "summary.json";
const REVIEW_FILE: &str = "review.json";
const MATCH_FILE: &str = "match.json";
const NOTICED_HEADING: &str = "## Noticed, not asked";
const TASK_TEXT: &str = "task.md";
const STORED_DIFF: &str = "rsdd.diff";
const MATCH_ROLE: &str = "match";
const MATCH_TRIES: u32 = 2;
/// What the reviewer is told in place of the repository path. The same text
/// goes to every version.
pub const NO_REPO: &str = "not available: the repository is not on this machine. Work from the task and the diff only, and do not look for the repository elsewhere";

const INTRO: &str = "# Offline check: reviewer versions on stored diffs\n\n**Tasks 1–5 are now tuning data.** An improvement here shows that the reviewer change does what it was meant to do. It does not show that RSDD works.\n\n**The reviewer had no access to the rest of the code.** Each run saw only the task text and the stored diff; the repository at the base commit was not available. In the evaluation, the reviewer could open the repository.\n\n";

pub struct Options {
    pub inputs: PathBuf,
    pub reference: Option<PathBuf>,
    pub out: PathBuf,
    pub rsdd_repo: Option<PathBuf>,
    pub v1_ref: String,
    pub versions: Vec<String>,
    pub tasks: Vec<String>,
    pub runs: u32,
    pub jobs: usize,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub agent: String,
    pub provider: Option<String>,
    pub bin: Option<String>,
    pub report_only: bool,
}

// Options of the commands that run one fixed brief. Not a doc comment: clap
// would show it as help.
#[derive(clap::Args)]
pub struct RunArgs {
    #[arg(
        long,
        help = "Directory with tasks/<id>/ and the stored inputs of each task"
    )]
    inputs: PathBuf,
    #[arg(
        long,
        help = "Directory with <id>.md reference lists; without it nothing is matched"
    )]
    reference: Option<PathBuf>,
    #[arg(long, help = "Output directory, outside the RSDD repository")]
    out: PathBuf,
    #[arg(
        long,
        help = "RSDD repository (default: the one this engine is built from)"
    )]
    rsdd_repo: Option<PathBuf>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Task ids (default: all in --inputs)"
    )]
    tasks: Vec<String>,
    #[arg(long, default_value_t = 3)]
    runs: u32,
    #[arg(long, default_value_t = 1, help = "Sessions run in parallel")]
    jobs: usize,
    #[arg(long, help = "Required for a new output directory")]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(long, default_value = "claude")]
    agent: String,
    #[arg(long)]
    provider: Option<String>,
    #[arg(long, help = "Agent CLI binary (default: the agent's name)")]
    bin: Option<String>,
    #[arg(long, help = "Rebuild report.md from finished runs; start no session")]
    report_only: bool,
}

impl RunArgs {
    fn into_options(self, version: &str) -> Options {
        Options {
            inputs: self.inputs,
            reference: self.reference,
            out: self.out,
            rsdd_repo: self.rsdd_repo,
            v1_ref: String::new(),
            versions: vec![version.to_string()],
            tasks: self.tasks,
            runs: self.runs,
            jobs: self.jobs,
            model: self.model,
            effort: self.effort,
            agent: self.agent,
            provider: self.provider,
            bin: self.bin,
            report_only: self.report_only,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Brief {
    source: String,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Setup {
    schema: u32,
    created_at: String,
    tool_version: String,
    rsdd_commit: String,
    model: String,
    effort: Option<String>,
    agent: String,
    agent_version: String,
    provider: Option<String>,
    briefs: BTreeMap<String, Brief>,
    match_prompt_sha256: String,
    repository_access: bool,
    /// Only for `offline-two-pass`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lists: Option<two_pass::Lists>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Review {
    task: String,
    version: String,
    run: u32,
    state: String,
    violations: Vec<String>,
    questions: Vec<String>,
    noticed: Vec<String>,
    sessions: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MatchResult {
    reference_sha256: String,
    items: usize,
    questions: usize,
    noticed: usize,
    state: String,
    error: Option<String>,
    matches: Vec<Match>,
}

#[derive(Clone)]
struct Unit {
    task: String,
    version: String,
    run: u32,
}

struct Env<'a> {
    layout: &'a Layout,
    agent: &'a str,
    settings: &'a AgentSettings,
    setup: &'a Setup,
    briefs: &'a BTreeMap<String, String>,
    match_template: &'a str,
    inputs: &'a Path,
    reference: Option<&'a Path>,
    deny: Vec<PathBuf>,
}

/// A checked output directory with its recorded setup.
struct Opened {
    layout: Layout,
    inputs: PathBuf,
    reference: Option<PathBuf>,
    tasks: Vec<String>,
    briefs: BTreeMap<String, String>,
    match_template: String,
    settings: AgentSettings,
    setup: Setup,
    deny: Vec<PathBuf>,
}

pub fn run(opts: Options) -> Result<()> {
    let opened = open(&opts, &[TASK_TEXT, STORED_DIFF], |repo, version| {
        load_brief(repo, version, &opts.v1_ref)
    })?;
    if !opts.report_only {
        run_units(&opened, &opts, |env, unit| process(env, unit, None))?;
    }
    let report = build_report(
        &opened.layout.root,
        &opened.setup,
        &opened.tasks,
        &opts.versions,
        opts.runs,
        opened.reference.as_deref(),
        &Wording {
            intro: INTRO,
            setup_notes: Vec::new(),
            lenient_items: false,
        },
    )?;
    write_report(&opened.layout.root, &report)
}

fn write_report(root: &Path, (text, summary): &(String, Value)) -> Result<()> {
    fs::write(root.join(REPORT_FILE), text)?;
    write_json(&root.join(SUMMARY_FILE), summary)?;
    println!("{}", root.join(REPORT_FILE).display());
    Ok(())
}

/// Checks the inputs and records the setup, or compares it with the recorded
/// one. `stored` names the files every task directory must have; `load`
/// returns the source and the text of a version's brief.
fn open(
    opts: &Options,
    stored: &[&str],
    load: impl Fn(&Path, &str) -> Result<(String, String)>,
) -> Result<Opened> {
    let inputs = canonical_dir(&opts.inputs, "inputs directory")?;
    let reference = match &opts.reference {
        Some(dir) => Some(canonical_dir(dir, "reference directory")?),
        None => None,
    };
    fs::create_dir_all(&opts.out)
        .with_context(|| format!("cannot create {}", opts.out.display()))?;
    let layout = Layout::open(&opts.out)?;
    let rsdd_repo = canonical_dir(
        &opts
            .rsdd_repo
            .clone()
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("..")),
        "RSDD repository",
    )?;
    layout.refuse_root_inside(&rsdd_repo, "RSDD repository")?;
    layout.refuse_root_inside(&inputs, "inputs directory")?;
    if let Some(dir) = &reference {
        layout.refuse_root_inside(dir, "reference directory")?;
    }

    let tasks = if opts.tasks.is_empty() {
        list_tasks(&inputs)?
    } else {
        opts.tasks.clone()
    };
    for task in &tasks {
        for name in stored {
            let path = inputs.join("tasks").join(task).join(name);
            if !path.is_file() {
                bail!("{} is missing", path.display());
            }
        }
        if let Some(dir) = &reference {
            let path = dir.join(format!("{task}.md"));
            reference::parse(
                &fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?,
            )
            .with_context(|| format!("in {}", path.display()))?;
        }
    }

    let mut briefs = BTreeMap::new();
    let mut brief_records = BTreeMap::new();
    for version in &opts.versions {
        let (source, text) = load(&rsdd_repo, version)?;
        brief_records.insert(
            version.clone(),
            Brief {
                source,
                sha256: sha256_bytes(text.as_bytes()),
            },
        );
        briefs.insert(version.clone(), text);
    }
    let match_template = fs::read_to_string(rsdd_repo.join(MATCH_PROMPT))
        .with_context(|| format!("cannot read {MATCH_PROMPT}"))?;

    let settings = AgentSettings {
        bin: opts.bin.clone(),
        args: Vec::new(),
        provider: opts.provider.clone(),
    };
    let adapter = agent::adapter(&opts.agent, &settings)?;
    let setup_path = layout.root.join(SETUP_FILE);
    let setup = if setup_path.exists() {
        let stored: Setup = read_json(&setup_path)?;
        check_setup(&stored, opts, &brief_records, &match_template)?;
        if !opts.report_only {
            let version = adapter.version()?;
            if version != stored.agent_version {
                bail!(
                    "agent CLI version changed: {} records `{}`, now `{version}`; use a new output directory",
                    setup_path.display(),
                    stored.agent_version
                );
            }
        }
        stored
    } else {
        if opts.report_only {
            bail!("{} does not exist; nothing to report", setup_path.display());
        }
        let Some(model) = opts.model.clone() else {
            bail!("--model is required for a new output directory");
        };
        let setup = Setup {
            schema: 1,
            created_at: now(),
            tool_version: TOOL_VERSION.to_string(),
            rsdd_commit: git(&rsdd_repo, &["rev-parse", "HEAD"])?,
            model,
            effort: opts.effort.clone(),
            agent: adapter.name().to_string(),
            agent_version: adapter.version()?,
            provider: opts.provider.clone(),
            briefs: brief_records.clone(),
            match_prompt_sha256: sha256_bytes(match_template.as_bytes()),
            repository_access: false,
            lists: None,
        };
        write_json(&setup_path, &setup)?;
        setup
    };

    let mut deny = vec![layout.root.clone(), rsdd_repo.clone(), inputs.clone()];
    deny.extend(reference.clone());
    Ok(Opened {
        layout,
        inputs,
        reference,
        tasks,
        briefs,
        match_template,
        settings,
        setup,
        deny,
    })
}

fn run_units(
    opened: &Opened,
    opts: &Options,
    process: impl Fn(&Env, &Unit) -> Result<String> + Sync,
) -> Result<()> {
    let env = Env {
        layout: &opened.layout,
        agent: &opts.agent,
        settings: &opened.settings,
        setup: &opened.setup,
        briefs: &opened.briefs,
        match_template: &opened.match_template,
        inputs: &opened.inputs,
        reference: opened.reference.as_deref(),
        deny: opened.deny.clone(),
    };
    // Runs are interleaved (run 1 of every task and version, then run 2,
    // ...) so that drift over time does not fall on one version.
    let mut queue = VecDeque::new();
    for run in 1..=opts.runs {
        for task in &opened.tasks {
            for version in &opts.versions {
                queue.push_back(Unit {
                    task: task.clone(),
                    version: version.clone(),
                    run,
                });
            }
        }
    }
    let total = queue.len();
    let queue = Mutex::new(queue);
    let errors = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..opts.jobs.max(1) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().expect("queue").pop_front();
                    let Some(unit) = next else { break };
                    let label = format!("{} {} run {}", unit.task, unit.version, unit.run);
                    match process(&env, &unit) {
                        Ok(note) => eprintln!("{label}: {note}"),
                        Err(error) => {
                            eprintln!("{label}: error: {error:#}");
                            errors
                                .lock()
                                .expect("errors")
                                .push(format!("{label}: {error:#}"));
                        }
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().expect("errors");
    eprintln!(
        "{} of {total} units finished without an engine error",
        total - errors.len()
    );
    Ok(())
}

fn list_tasks(inputs: &Path) -> Result<Vec<String>> {
    let dir = inputs.join("tasks");
    let mut tasks = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            tasks.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    tasks.sort();
    if tasks.is_empty() {
        bail!("{} has no task directories", dir.display());
    }
    Ok(tasks)
}

/// `v1` is read from the git ref that keeps the frozen brief; any other
/// version name is read from the working tree.
fn load_brief(repo: &Path, version: &str, v1_ref: &str) -> Result<(String, String)> {
    if version == "v1" {
        let spec = format!("{v1_ref}:{REVIEWER_BRIEF}");
        // Not `util::git`, which trims: the brief must keep its exact bytes.
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["show", &spec])
            .output()
            .with_context(|| format!("cannot run git in {}", repo.display()))?;
        if !output.status.success() {
            bail!(
                "git show {spec} failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let text = String::from_utf8(output.stdout).context("the v1 brief is not UTF-8")?;
        let commit = git(repo, &["rev-parse", &format!("{v1_ref}^{{commit}}")])?;
        Ok((format!("git {v1_ref} ({commit})"), text))
    } else {
        from_working_tree(repo, REVIEWER_BRIEF)
    }
}

fn from_working_tree(repo: &Path, name: &str) -> Result<(String, String)> {
    let path = repo.join(name);
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let commit = git(repo, &["rev-parse", "HEAD"])?;
    let dirty = !git(repo, &["status", "--porcelain", "--", name])?.is_empty();
    let state = if dirty { ", uncommitted changes" } else { "" };
    Ok((format!("working tree at {commit}{state}"), text))
}

fn check_setup(
    stored: &Setup,
    opts: &Options,
    briefs: &BTreeMap<String, Brief>,
    match_template: &str,
) -> Result<()> {
    let mut problems = Vec::new();
    if let Some(model) = &opts.model
        && model != &stored.model
    {
        problems.push(format!(
            "model `{}` recorded, `{model}` given",
            stored.model
        ));
    }
    if opts.effort.is_some() && opts.effort != stored.effort {
        problems.push(format!(
            "effort {:?} recorded, {:?} given",
            stored.effort, opts.effort
        ));
    }
    if opts.agent != stored.agent {
        problems.push(format!(
            "agent `{}` recorded, `{}` given",
            stored.agent, opts.agent
        ));
    }
    for (version, brief) in briefs {
        match stored.briefs.get(version) {
            Some(recorded) if recorded.sha256 == brief.sha256 => {}
            Some(_) => problems.push(format!(
                "the {version} brief changed since this directory was started"
            )),
            None => problems.push(format!(
                "version {version} is not recorded in this directory"
            )),
        }
    }
    if sha256_bytes(match_template.as_bytes()) != stored.match_prompt_sha256 {
        problems.push(format!(
            "{MATCH_PROMPT} changed since this directory was started"
        ));
    }
    if !problems.is_empty() {
        bail!(
            "the output directory was started with another setup: {}; use a new output directory",
            problems.join("; ")
        );
    }
    Ok(())
}

fn run_dir(root: &Path, unit: &Unit) -> PathBuf {
    root.join("runs")
        .join(&unit.task)
        .join(&unit.version)
        .join(format!("{:02}", unit.run))
}

/// `list` is the rendered first-pass list, for `offline-two-pass` only.
fn process(env: &Env, unit: &Unit, list: Option<&str>) -> Result<String> {
    let dir = run_dir(&env.layout.root, unit);
    let mut notes = Vec::new();
    let review = keep_or_run(
        &dir,
        REVIEW_FILE,
        "review",
        &mut notes,
        |r: &Review| r.state == "done",
        || run_review(env, unit, &dir, list),
    )?;
    notes.push(format!(
        "review {}: {} questions, {} noticed{}",
        review.state,
        review.questions.len(),
        review.noticed.len(),
        if review.violations.is_empty() {
            String::new()
        } else {
            format!(", {} violation notes", review.violations.len())
        }
    ));
    if review.state != "done" {
        return Ok(notes.join("; "));
    }
    if let Some(reference) = env.reference {
        let result = run_match(
            env,
            unit,
            &dir,
            &review.questions,
            &review.noticed,
            reference,
        )?;
        notes.push(format!(
            "match {}: {} pairs",
            result.state,
            result.matches.len()
        ));
    }
    Ok(notes.join("; "))
}

/// Keeps a finished run; a failed or interrupted one is set aside, never
/// overwritten, and runs again.
pub fn keep_or_run<T: serde::de::DeserializeOwned>(
    dir: &Path,
    file: &str,
    what: &str,
    notes: &mut Vec<String>,
    is_done: impl Fn(&T) -> bool,
    run: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let path = dir.join(file);
    if path.exists() {
        let stored: T = read_json(&path)?;
        if is_done(&stored) {
            notes.push(format!("{what} kept"));
            return Ok(stored);
        }
        set_aside(dir)?;
        notes.push(format!("failed {what} set aside and run again"));
    } else if dir.exists() {
        set_aside(dir)?;
        notes.push(format!("interrupted {what} set aside and run again"));
    }
    run()
}

fn set_aside(dir: &Path) -> Result<()> {
    let stamp = now().replace([':', '-'], "");
    let target = dir.with_file_name(format!(
        "{}.set-aside-{stamp}",
        dir.file_name().unwrap_or_default().to_string_lossy()
    ));
    fs::rename(dir, &target).with_context(|| format!("cannot move {} aside", dir.display()))
}

fn session(env: &Env, out: &Path, plan: SessionPlan) -> Result<SessionRun> {
    // One adapter per session: adapters are not shared between threads.
    let adapter = agent::adapter(env.agent, env.settings)?;
    execute_session(
        adapter.as_ref(),
        &env.setup.model,
        env.setup.effort.as_deref(),
        &env.layout.root,
        out,
        plan,
    )
}

/// The staging path is opaque, so the version name never reaches a session
/// through a file path.
fn staging(env: &Env, unit: &Unit, role: &str) -> Result<PathBuf> {
    let key = format!("{}\n{}\n{}", unit.task, unit.version, unit.run);
    let id = &sha256_bytes(key.as_bytes())[..16];
    fresh_staging(&env.layout.staging("offline", id, role))
}

fn run_review(env: &Env, unit: &Unit, dir: &Path, list: Option<&str>) -> Result<Review> {
    fs::create_dir_all(dir)?;
    let staging = staging(env, unit, REVIEWER)?;
    let source = env.inputs.join("tasks").join(&unit.task);
    let task_file = staging.join(TASK_TEXT);
    let diff_file = staging.join("diff.patch");
    fs::copy(source.join(TASK_TEXT), &task_file)?;
    fs::copy(source.join(STORED_DIFF), &diff_file)?;
    let task_path = path_text(&task_file);
    let diff_path = path_text(&diff_file);
    let list_path = path_text(&staging.join(two_pass::LIST_FILE));
    let mut values = vec![
        ("TASK_FILE", task_path.as_str()),
        ("DIFF_FILE", diff_path.as_str()),
    ];
    if let Some(list) = list {
        fs::write(&list_path, list)?;
        values.push(("DECISIONS_FILE", list_path.as_str()));
        values.push(("REPO_DIR", two_pass::NO_REPO));
    } else {
        values.push(("REPO_DIR", NO_REPO));
    }
    let prompt = render(&env.briefs[&unit.version], &values)?;
    let checked = checked_session(
        env,
        dir,
        &staging,
        REVIEWER,
        &prompt,
        |text| {
            let mut found = review_violations(text);
            if let Some(list) = list {
                found.extend(two_pass::accounting_violations(text, list));
            }
            found
        },
        resume_prompt,
    )?;
    let (questions, noticed) = split_review(&checked.final_text);
    let review = Review {
        task: unit.task.clone(),
        version: unit.version.clone(),
        run: unit.run,
        state: if checked.failed { "failed" } else { "done" }.to_string(),
        violations: checked.violations,
        questions,
        noticed,
        sessions: checked.sessions,
    };
    write_json(&dir.join(REVIEW_FILE), &review)?;
    Ok(review)
}

struct Checked {
    final_text: String,
    failed: bool,
    violations: Vec<String>,
    sessions: Vec<Value>,
}

/// Runs one fresh session. As in SKILL.md, an output that breaks the rules
/// goes back once.
fn checked_session(
    env: &Env,
    dir: &Path,
    staging: &Path,
    role: &str,
    prompt: &str,
    check: impl Fn(&str) -> Vec<String>,
    send_back: impl Fn(&[String]) -> String,
) -> Result<Checked> {
    let first = session(
        env,
        dir,
        SessionPlan {
            role,
            file_suffix: Some(role),
            prompt,
            cwd: staging,
            staging,
            skills: &[],
            deny: &env.deny,
            mode: Mode::Headless,
        },
    )?;
    let mut checked = Checked {
        final_text: first.final_text.clone(),
        failed: first.record.is_error,
        violations: Vec::new(),
        sessions: vec![serde_json::to_value(&first.record)?],
    };
    let found = check(&first.final_text);
    if checked.failed || found.is_empty() {
        return Ok(checked);
    }
    checked.violations.push(format!(
        "the {role} output broke the rules and was sent back once: {}",
        found.join("; ")
    ));
    let resume_role = format!("{role}-resume");
    let resumed = session(
        env,
        dir,
        SessionPlan {
            role: &resume_role,
            file_suffix: Some(&resume_role),
            prompt: &send_back(&found),
            cwd: staging,
            staging,
            skills: &[],
            deny: &env.deny,
            mode: Mode::Resume {
                session_id: &first.record.id,
                env: &first.env,
            },
        },
    )?;
    checked
        .sessions
        .push(serde_json::to_value(&resumed.record)?);
    if resumed.record.is_error {
        checked.failed = true;
        return Ok(checked);
    }
    let again = check(&resumed.final_text);
    if !again.is_empty() {
        checked.violations.push(format!(
            "the {role} output still breaks the rules after it was sent back: {}",
            again.join("; ")
        ));
    }
    checked.final_text = resumed.final_text;
    Ok(checked)
}

/// The reviewer's numbered questions (each block in full) and its "Noticed,
/// not asked" lines. Every other section, such as v2's "Core of the change",
/// is ignored.
pub fn split_review(text: &str) -> (Vec<String>, Vec<String>) {
    let questions = decision_section(text)
        .blocks
        .into_iter()
        .map(|b| b.text.trim().to_string())
        .collect();
    (questions, section_lines(text, NOTICED_HEADING))
}

/// The bullets of a `##` section, each with its continuation lines.
fn section_lines(text: &str, heading: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.starts_with("## ") || trimmed == "##" {
            inside = trimmed == heading;
            continue;
        }
        if !inside || trimmed.trim().is_empty() || trimmed.trim().chars().all(|c| c == '`') {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            found.push(rest.trim().to_string());
        } else if let Some(last) = found.last_mut() {
            last.push(' ');
            last.push_str(trimmed.trim());
        }
    }
    found
}

fn run_match(
    env: &Env,
    unit: &Unit,
    dir: &Path,
    questions: &[String],
    noticed: &[String],
    reference: &Path,
) -> Result<MatchResult> {
    let ref_path = reference.join(format!("{}.md", unit.task));
    let ref_text = fs::read_to_string(&ref_path)?;
    let reference_sha256 = sha256_bytes(ref_text.as_bytes());
    let path = dir.join(MATCH_FILE);
    if path.exists() {
        let stored: MatchResult = read_json(&path)?;
        if stored.reference_sha256 == reference_sha256 && stored.state == "done" {
            return Ok(stored);
        }
    }
    let items: Vec<Item> = reference::parse(&ref_text)?;
    // Questions first, then noticed lines, numbered as one list. The matcher
    // is not told which entries were questions.
    let entries: Vec<QuestionText> = questions
        .iter()
        .chain(noticed)
        .enumerate()
        .map(|(i, text)| QuestionText {
            number: i + 1,
            text: text.clone(),
        })
        .collect();
    let mut result = MatchResult {
        reference_sha256,
        items: items.len(),
        questions: questions.len(),
        noticed: noticed.len(),
        state: "done".to_string(),
        error: None,
        matches: Vec::new(),
    };
    if entries.is_empty() {
        write_json(&path, &result)?;
        return Ok(result);
    }
    let task_bytes = fs::read(env.inputs.join("tasks").join(&unit.task).join(TASK_TEXT))?;
    let items_json = serde_json::to_vec_pretty(&items)?;
    let entries_json = serde_json::to_vec_pretty(&entries)?;
    let match_root = dir.join("match");
    fs::create_dir_all(&match_root)?;
    let first_free = (1..)
        .find(|n| !match_root.join(format!("{n:03}")).exists())
        .expect("a free attempt number");
    let mut last_error = String::new();
    for attempt in first_free..first_free + MATCH_TRIES {
        let out = match_root.join(format!("{attempt:03}"));
        fs::create_dir_all(&out)?;
        let staging = staging(env, unit, MATCH_ROLE)?;
        let inputs = staging.join("inputs");
        fs::create_dir_all(&inputs)?;
        fs::write(inputs.join("task.md"), &task_bytes)?;
        fs::write(inputs.join("items.json"), &items_json)?;
        fs::write(inputs.join("questions.json"), &entries_json)?;
        let prompt = render(
            brief_body(env.match_template),
            &[
                ("TASK_FILE", &path_text(&inputs.join("task.md"))),
                ("ITEMS_FILE", &path_text(&inputs.join("items.json"))),
                ("QUESTIONS_FILE", &path_text(&inputs.join("questions.json"))),
            ],
        )?;
        let run = session(
            env,
            &out,
            SessionPlan {
                role: MATCH_ROLE,
                file_suffix: None,
                prompt: &prompt,
                cwd: &inputs,
                staging: &staging,
                skills: &[],
                deny: &env.deny,
                mode: Mode::Headless,
            },
        )?;
        if run.record.is_error {
            last_error = format!("attempt {attempt:03}: the agent session reported an error");
            continue;
        }
        match parse_matches(&run.final_text, items.len(), entries.len()) {
            Ok(matches) => {
                result.matches = matches;
                write_json(&path, &result)?;
                return Ok(result);
            }
            Err(reason) => last_error = format!("attempt {attempt:03}: {reason}"),
        }
    }
    result.state = "failed".to_string();
    result.error = Some(last_error);
    write_json(&path, &result)?;
    Ok(result)
}

#[derive(Debug, Clone, Serialize)]
struct RunScore {
    run: u32,
    asked: usize,
    noticed: usize,
    raised_strict: Vec<usize>,
    raised_lenient: Vec<usize>,
    noticed_only_strict: Vec<usize>,
    noticed_only_lenient: Vec<usize>,
    absent_strict: Vec<usize>,
    absent_lenient: Vec<usize>,
    off_list_strict: usize,
    off_list_lenient: usize,
    violations: usize,
}

fn score_run(review: &Review, result: &MatchResult) -> RunScore {
    let q = review.questions.len();
    let pick = |lenient: bool, from_questions: bool| -> BTreeSet<usize> {
        result
            .matches
            .iter()
            .filter(|m| lenient || m.reading == Reading::Strict)
            .filter(|m| (m.question <= q) == from_questions)
            .map(|m| m.item)
            .collect()
    };
    let all: BTreeSet<usize> = (1..=result.items).collect();
    let mut score = RunScore {
        run: review.run,
        asked: q,
        noticed: review.noticed.len(),
        raised_strict: Vec::new(),
        raised_lenient: Vec::new(),
        noticed_only_strict: Vec::new(),
        noticed_only_lenient: Vec::new(),
        absent_strict: Vec::new(),
        absent_lenient: Vec::new(),
        off_list_strict: 0,
        off_list_lenient: 0,
        violations: review.violations.len(),
    };
    for lenient in [false, true] {
        let raised = pick(lenient, true);
        let noticed: BTreeSet<usize> = pick(lenient, false).difference(&raised).copied().collect();
        let absent: Vec<usize> = all
            .iter()
            .filter(|i| !raised.contains(i) && !noticed.contains(i))
            .copied()
            .collect();
        let off = (1..=q)
            .filter(|n| {
                !result
                    .matches
                    .iter()
                    .any(|m| m.question == *n && (lenient || m.reading == Reading::Strict))
            })
            .count();
        if lenient {
            score.raised_lenient = raised.into_iter().collect();
            score.noticed_only_lenient = noticed.into_iter().collect();
            score.absent_lenient = absent;
            score.off_list_lenient = off;
        } else {
            score.raised_strict = raised.into_iter().collect();
            score.noticed_only_strict = noticed.into_iter().collect();
            score.absent_strict = absent;
            score.off_list_strict = off;
        }
    }
    score
}

fn spread(values: &[usize]) -> String {
    if values.is_empty() {
        return "–".to_string();
    }
    let min = values.iter().min().unwrap();
    let max = values.iter().max().unwrap();
    let mean = values.iter().sum::<usize>() as f64 / values.len() as f64;
    if min == max {
        format!("{mean:.1}")
    } else {
        format!("{mean:.1} ({min}–{max})")
    }
}

fn pair(strict: &[usize], lenient: &[usize]) -> String {
    let s = spread(strict);
    let l = spread(lenient);
    if s == l { s } else { format!("{s} / {l}") }
}

fn list(values: &[usize]) -> String {
    if values.is_empty() {
        "none".to_string()
    } else {
        values
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

type Scores = BTreeMap<(String, String), Vec<RunScore>>;

/// What differs between the reports of `offline` and `offline-two-pass`.
struct Wording<'a> {
    intro: &'a str,
    setup_notes: Vec<String>,
    /// Also give the lenient reading in the tables per item.
    lenient_items: bool,
}

fn build_report(
    root: &Path,
    setup: &Setup,
    tasks: &[String],
    versions: &[String],
    runs: u32,
    reference: Option<&Path>,
    wording: &Wording,
) -> Result<(String, Value)> {
    let mut scores: Scores = BTreeMap::new();
    let mut missing = Vec::new();
    let mut items_of: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for task in tasks {
        if let Some(dir) = reference {
            items_of.insert(
                task.clone(),
                reference::parse(&fs::read_to_string(dir.join(format!("{task}.md")))?)?,
            );
        }
        for version in versions {
            let entry = scores.entry((task.clone(), version.clone())).or_default();
            for run in 1..=runs {
                let dir = run_dir(
                    root,
                    &Unit {
                        task: task.clone(),
                        version: version.clone(),
                        run,
                    },
                );
                let review: Option<Review> = read_json(&dir.join(REVIEW_FILE)).ok();
                let result: Option<MatchResult> = read_json(&dir.join(MATCH_FILE)).ok();
                match (review, result) {
                    (Some(r), Some(m)) if r.state == "done" && m.state == "done" => {
                        entry.push(score_run(&r, &m))
                    }
                    (Some(r), _) if r.state == "done" && reference.is_none() => {
                        entry.push(score_run(
                            &r,
                            &MatchResult {
                                reference_sha256: String::new(),
                                items: 0,
                                questions: r.questions.len(),
                                noticed: r.noticed.len(),
                                state: "done".to_string(),
                                error: None,
                                matches: Vec::new(),
                            },
                        ))
                    }
                    _ => missing.push(format!("{task} {version} run {run}")),
                }
            }
        }
    }

    let mut out = String::new();
    out.push_str(wording.intro);
    let _ = writeln!(out, "## Setup\n");
    let _ = writeln!(
        out,
        "- Model: `{}`, effort: `{}`",
        setup.model,
        setup.effort.as_deref().unwrap_or("default")
    );
    let _ = writeln!(
        out,
        "- Agent CLI: `{}` {}",
        setup.agent, setup.agent_version
    );
    for (version, brief) in &setup.briefs {
        let _ = writeln!(
            out,
            "- Reviewer {version}: {} (sha256 `{}`)",
            brief.source,
            &brief.sha256[..12]
        );
    }
    for note in &wording.setup_notes {
        let _ = writeln!(out, "- {note}");
    }
    let _ = writeln!(
        out,
        "- Matching: `{MATCH_PROMPT}` (sha256 `{}`), one fresh session per reviewer run. The matcher sees the task, the reference list and one numbered list of the reviewer's questions followed by its \"Noticed, not asked\" lines. It is not told the reviewer version or which entries were questions. Up to {MATCH_TRIES} attempts if its output is invalid.",
        &setup.match_prompt_sha256[..12]
    );
    let _ = writeln!(
        out,
        "- Runs per task and version: {runs}, in fresh sessions, interleaved."
    );
    let _ = writeln!(
        out,
        "- Cells show the mean over runs and the range in brackets. `a / b` gives the strict reading, then the lenient reading, when they differ.\n"
    );
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "**Incomplete:** {} runs have no finished review and match and are left out: {}.\n",
            missing.len(),
            missing.join(", ")
        );
    }

    let mut summary_rows = Vec::new();
    let _ = writeln!(out, "## Summary over all tasks\n");
    let _ = writeln!(
        out,
        "Per run index, the counts are summed over the tasks; the cell gives the mean of these sums and their range. Run indices are not paired across tasks in any meaningful way, so the range is indicative.\n"
    );
    let _ = writeln!(
        out,
        "| Version | Asked | Noticed lines | Raised as question | Only noticed | Absent | Questions off the list | Runs sent back |"
    );
    let _ = writeln!(
        out,
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );
    let total_items: usize = items_of.values().map(Vec::len).sum();
    for version in versions {
        let mut sums: BTreeMap<u32, [usize; 11]> = BTreeMap::new();
        for task in tasks {
            for s in &scores[&(task.clone(), version.clone())] {
                let e = sums.entry(s.run).or_default();
                e[0] += s.asked;
                e[1] += s.noticed;
                e[2] += s.raised_strict.len();
                e[3] += s.raised_lenient.len();
                e[4] += s.noticed_only_strict.len();
                e[5] += s.noticed_only_lenient.len();
                e[6] += s.absent_strict.len();
                e[7] += s.absent_lenient.len();
                e[8] += s.off_list_strict;
                e[9] += s.off_list_lenient;
                e[10] += usize::from(s.violations > 0);
            }
        }
        let col = |i: usize| sums.values().map(|v| v[i]).collect::<Vec<_>>();
        let _ = writeln!(
            out,
            "| {version} | {} | {} | {} | {} | {} | {} | {} |",
            spread(&col(0)),
            spread(&col(1)),
            pair(&col(2), &col(3)),
            pair(&col(4), &col(5)),
            pair(&col(6), &col(7)),
            pair(&col(8), &col(9)),
            spread(&col(10)),
        );
        summary_rows.push(json!({"version": version, "by_run": sums.iter().map(|(run, v)| json!({
            "run": run, "asked": v[0], "noticed": v[1], "raised_strict": v[2], "raised_lenient": v[3],
            "noticed_only_strict": v[4], "noticed_only_lenient": v[5], "absent_strict": v[6],
            "absent_lenient": v[7], "off_list_strict": v[8], "off_list_lenient": v[9], "sent_back": v[10]
        })).collect::<Vec<_>>()}));
    }
    if reference.is_some() {
        let _ = writeln!(out, "\nReference items in all tasks: {total_items}.\n");
    } else {
        let _ = writeln!(
            out,
            "\nNo reference list was given: only question counts are reported.\n"
        );
    }

    let _ = writeln!(out, "## Per task\n");
    let mut task_rows = Vec::new();
    for task in tasks {
        let n_items = items_of.get(task).map_or(0, Vec::len);
        let _ = writeln!(out, "### {task} ({n_items} reference items)\n");
        let _ = writeln!(
            out,
            "| Version | Asked | Raised as question | Only noticed | Absent | Questions off the list |"
        );
        let _ = writeln!(out, "| --- | ---: | ---: | ---: | ---: | ---: |");
        for version in versions {
            let s = &scores[&(task.clone(), version.clone())];
            let get = |f: &dyn Fn(&RunScore) -> usize| s.iter().map(f).collect::<Vec<_>>();
            let _ = writeln!(
                out,
                "| {version} | {} | {} | {} | {} | {} |",
                spread(&get(&|r| r.asked)),
                pair(
                    &get(&|r| r.raised_strict.len()),
                    &get(&|r| r.raised_lenient.len())
                ),
                pair(
                    &get(&|r| r.noticed_only_strict.len()),
                    &get(&|r| r.noticed_only_lenient.len())
                ),
                pair(
                    &get(&|r| r.absent_strict.len()),
                    &get(&|r| r.absent_lenient.len())
                ),
                pair(&get(&|r| r.off_list_strict), &get(&|r| r.off_list_lenient)),
            );
            task_rows.push(json!({"task": task, "version": version, "runs": s}));
        }
        if let Some(items) = items_of.get(task) {
            let _ = writeln!(
                out,
                "\nPer item{}: in how many runs the item was raised as a question (Q) or only noticed (N).\n",
                if wording.lenient_items {
                    ""
                } else {
                    ", strict reading"
                }
            );
            let mut header = String::from("| Item |");
            let mut rule = String::from("| --- |");
            for version in versions {
                if wording.lenient_items {
                    let _ = write!(header, " {version}, strict | {version}, lenient |");
                    rule.push_str(" --- | --- |");
                } else {
                    let _ = write!(header, " {version} |");
                    rule.push_str(" --- |");
                }
            }
            let _ = writeln!(out, "{header}\n{rule}");
            for item in items {
                let mut row = format!("| {}. {} |", item.item, item.text.replace('|', "\\|"));
                for version in versions {
                    let s = &scores[&(task.clone(), version.clone())];
                    let mut cell =
                        |raised: &dyn Fn(&RunScore) -> bool,
                         noticed: &dyn Fn(&RunScore) -> bool| {
                            let q = s.iter().filter(|r| raised(r)).count();
                            let n = s.iter().filter(|r| noticed(r)).count();
                            let _ = write!(row, " Q {q}/{} · N {n}/{} |", s.len(), s.len());
                        };
                    cell(&|r| r.raised_strict.contains(&item.item), &|r| {
                        r.noticed_only_strict.contains(&item.item)
                    });
                    if wording.lenient_items {
                        cell(&|r| r.raised_lenient.contains(&item.item), &|r| {
                            r.noticed_only_lenient.contains(&item.item)
                        });
                    }
                }
                let _ = writeln!(out, "{row}");
            }
        }
        out.push('\n');
        for version in versions {
            for s in &scores[&(task.clone(), version.clone())] {
                let _ = writeln!(
                    out,
                    "- {version} run {}: asked {}, raised {} (strict) / {} (lenient), only noticed {} / {}{}",
                    s.run,
                    s.asked,
                    list(&s.raised_strict),
                    list(&s.raised_lenient),
                    list(&s.noticed_only_strict),
                    list(&s.noticed_only_lenient),
                    if s.violations > 0 {
                        ", output sent back once"
                    } else {
                        ""
                    }
                );
            }
        }
        out.push('\n');
    }
    let summary = json!({
        "schema": 1,
        "tuning_data": true,
        "repository_access": setup.repository_access,
        "setup": setup,
        "missing": missing,
        "summary": summary_rows,
        "tasks": task_rows,
    });
    Ok((out, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REVIEW: &str = "## Decisions to confirm\n\n### 1. Ring reuse\n- **Now:** reuses (`a.rs:3`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** k — k\n  - **A:** a — a\n\n## Noticed, not asked\n- Sightings are sorted by date,\n  oldest first.\n- Site codes are upper-cased.\n\n## Core of the change\n- [open, asked 1] rings are reused\n";

    #[test]
    fn split_takes_questions_and_noticed_but_not_core() {
        let (questions, noticed) = split_review(REVIEW);
        assert_eq!(questions.len(), 1);
        assert!(questions[0].starts_with("### 1. Ring reuse"));
        assert_eq!(
            noticed,
            [
                "Sightings are sorted by date, oldest first.",
                "Site codes are upper-cased."
            ]
        );
    }

    fn m(item: usize, question: usize, reading: Reading) -> Match {
        Match {
            item,
            question,
            kind: crate::score::MatchType::Partial,
            reading,
            reason: "r".to_string(),
        }
    }

    #[test]
    fn noticed_counts_only_when_no_question_raised_the_item() {
        let review = Review {
            task: "t".into(),
            version: "v".into(),
            run: 1,
            state: "done".into(),
            violations: vec![],
            questions: vec!["q1".into(), "q2".into()],
            noticed: vec!["n1".into(), "n2".into()],
            sessions: vec![],
        };
        let result = MatchResult {
            reference_sha256: String::new(),
            items: 4,
            questions: 2,
            noticed: 2,
            state: "done".into(),
            error: None,
            matches: vec![
                m(1, 1, Reading::Strict),
                m(1, 3, Reading::Strict),
                m(2, 4, Reading::Strict),
                m(3, 2, Reading::Lenient),
            ],
        };
        let s = score_run(&review, &result);
        assert_eq!(s.raised_strict, [1]);
        assert_eq!(s.raised_lenient, [1, 3]);
        assert_eq!(s.noticed_only_strict, [2]);
        assert_eq!(s.absent_strict, [3, 4]);
        assert_eq!(s.absent_lenient, [4]);
        assert_eq!(s.off_list_strict, 1);
        assert_eq!(s.off_list_lenient, 0);
    }
}
