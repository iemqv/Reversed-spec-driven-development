use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::config::Layout;
use crate::freeze::Freeze;
use crate::task::Manifest;
use crate::util::{TOOL_VERSION, now, seal_dir, write_json};
use crate::variant::{
    AgentRecord, FileRecord, Mode, OpenAgent, SessionPlan, SessionRecord, ToolRecord, deny_list,
    execute_session, fresh_staging,
};

pub const META_FILE: &str = "meta.json";
pub const OUTPUT_FILE: &str = "output.md";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LlmState {
    Running,
    Done,
    Failed,
    Rejected,
}

impl LlmState {
    pub fn describe(self) -> &'static str {
        match self {
            LlmState::Running => "running or interrupted",
            LlmState::Done => "done",
            LlmState::Failed => "failed",
            LlmState::Rejected => "rejected",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmAttempt {
    pub attempt: u32,
    pub dir: String,
    pub input: String,
    pub state: LlmState,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
struct Meta<'a> {
    schema: u32,
    task: &'a str,
    step: &'a str,
    attempt: u32,
    input: &'a str,
    state: LlmState,
    error: Option<&'a str>,
    tool: ToolRecord,
    agent: &'a AgentRecord,
    model: &'a str,
    effort: Option<&'a str>,
    deny: &'a [PathBuf],
    staged: &'a [FileRecord],
    session: &'a SessionRecord,
    started_at: &'a str,
    ended_at: &'a str,
}

pub struct StepRequest<'a> {
    pub step: &'a str,
    pub input: &'a str,
    pub staged: Vec<(String, Vec<u8>)>,
    pub workdir: Option<PathBuf>,
    pub own_worktree: Option<&'a str>,
}

pub fn latest<'m>(manifest: &'m Manifest, step: &str, input: &str) -> Option<&'m LlmAttempt> {
    manifest
        .llm
        .get(step)?
        .iter()
        .rev()
        .find(|attempt| attempt.input == input)
}

pub fn run_step<T>(
    layout: &Layout,
    freeze: &Freeze,
    agent: &OpenAgent,
    manifest: &mut Manifest,
    request: StepRequest,
    prompt: impl FnOnce(&Path) -> Result<String>,
    validate: impl FnOnce(&str) -> std::result::Result<T, String>,
) -> Result<(LlmAttempt, std::result::Result<T, String>)> {
    let attempts = manifest.llm.entry(request.step.to_string()).or_default();
    let attempt = attempts.last().map_or(1, |a| a.attempt + 1);
    let rel_dir = format!("llm/{}/{attempt:03}", request.step);
    let dir = layout.task_dir(&manifest.id).join(&rel_dir);
    if dir.exists() {
        anyhow::bail!(
            "{} already exists; raw outputs are never overwritten",
            dir.display()
        );
    }
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let started_at = now();
    attempts.push(LlmAttempt {
        attempt,
        dir: rel_dir.clone(),
        input: request.input.to_string(),
        state: LlmState::Running,
        started_at: started_at.clone(),
        ended_at: None,
        error: None,
    });
    manifest.save(layout)?;

    let outcome = execute(
        layout, freeze, agent, manifest, &request, attempt, &dir, prompt,
    );
    let ended_at = now();
    let (session, files, staged, final_text) = match outcome {
        Ok(parts) => parts,
        Err(error) => {
            seal_dir(&dir)?;
            update(manifest, request.step, attempt, |a| {
                a.state = LlmState::Failed;
                a.ended_at = Some(ended_at.clone());
                a.error = Some(format!("{error:#}"));
            });
            manifest.save(layout)?;
            return Err(error);
        }
    };
    let (state, error, result) = if session.is_error {
        let message = "the agent session reported an error".to_string();
        (LlmState::Failed, Some(message.clone()), Err(message))
    } else {
        match validate(&final_text) {
            Ok(value) => (LlmState::Done, None, Ok(value)),
            Err(message) => (LlmState::Rejected, Some(message.clone()), Err(message)),
        }
    };
    let deny = deny_list(layout, freeze, manifest, request.own_worktree);
    write_json(
        &dir.join(META_FILE),
        &Meta {
            schema: 1,
            task: &manifest.id,
            step: request.step,
            attempt,
            input: request.input,
            state,
            error: error.as_deref(),
            tool: ToolRecord {
                version: TOOL_VERSION.to_string(),
                rsdd_commit: freeze.rsdd_commit.clone(),
            },
            agent: &agent.record,
            model: &freeze.model,
            effort: freeze.effort.as_deref(),
            deny: &deny,
            staged: &staged,
            session: &session,
            started_at: &started_at,
            ended_at: &ended_at,
        },
    )?;
    seal_dir(&dir)?;
    for file in &files {
        manifest
            .files
            .insert(format!("{rel_dir}/{}", file.file), file.sha256.clone());
    }
    let record = update(manifest, request.step, attempt, |a| {
        a.state = state;
        a.ended_at = Some(ended_at.clone());
        a.error = error.clone();
    });
    manifest.save(layout)?;
    Ok((record, result))
}

type Executed = (SessionRecord, Vec<FileRecord>, Vec<FileRecord>, String);

#[allow(clippy::too_many_arguments)]
fn execute(
    layout: &Layout,
    freeze: &Freeze,
    agent: &OpenAgent,
    manifest: &Manifest,
    request: &StepRequest,
    attempt: u32,
    dir: &Path,
    prompt: impl FnOnce(&Path) -> Result<String>,
) -> Result<Executed> {
    let staging = fresh_staging(&layout.staging(
        &manifest.id,
        "llm",
        &format!("{}-{attempt:03}", request.step),
    ))?;
    let inputs = staging.join("inputs");
    fs::create_dir_all(&inputs)?;
    let mut staged = Vec::new();
    for (name, bytes) in &request.staged {
        fs::write(inputs.join(name), bytes)?;
        staged.push(FileRecord {
            file: name.clone(),
            sha256: crate::util::sha256_bytes(bytes),
        });
    }
    let prompt = prompt(&inputs)?;
    let deny = deny_list(layout, freeze, manifest, request.own_worktree);
    let cwd = request.workdir.clone().unwrap_or_else(|| inputs.clone());
    let run = execute_session(
        agent.adapter.as_ref(),
        &freeze.model,
        freeze.effort.as_deref(),
        &layout.root,
        dir,
        SessionPlan {
            role: request.step,
            file_suffix: None,
            prompt: &prompt,
            cwd: &cwd,
            staging: &staging,
            skills: &[],
            deny: &deny,
            mode: Mode::Headless,
        },
    )?;
    Ok((run.record, run.files, staged, run.final_text))
}

fn update(
    manifest: &mut Manifest,
    step: &str,
    attempt: u32,
    change: impl FnOnce(&mut LlmAttempt),
) -> LlmAttempt {
    let record = manifest
        .llm
        .get_mut(step)
        .and_then(|attempts| attempts.iter_mut().find(|a| a.attempt == attempt))
        .expect("llm attempt");
    change(record);
    record.clone()
}
