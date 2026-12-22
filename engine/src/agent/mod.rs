pub mod claude;
pub mod pi;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::AgentSettings;
use crate::util::now;

pub const AGENTS: &[&str] = &["claude", "pi"];

#[derive(Debug, Clone, Default, Serialize)]
pub struct AgentEnv {
    pub set: Vec<(String, String)>,
    pub args: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SessionRequest {
    pub prompt: String,
    pub cwd: PathBuf,
    pub readable_dirs: Vec<PathBuf>,
    pub model: String,
    pub effort: Option<String>,
    pub env: AgentEnv,
    pub remove_env: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SessionResult {
    pub session_id: String,
    pub final_text: String,
    pub is_error: bool,
    pub native_transcript: Option<PathBuf>,
    pub stdout: Option<Vec<u8>>,
    pub stderr: Option<Vec<u8>>,
    pub started_at: String,
    pub ended_at: String,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub role: String,
    pub text: String,
    pub timestamp: Option<String>,
}

pub trait AgentCli {
    fn name(&self) -> &str;
    fn bin(&self) -> &str;
    fn version(&self) -> Result<String>;
    fn prepare_home(&self, home: &Path, skills: &[PathBuf], deny: &[PathBuf]) -> Result<AgentEnv>;
    fn run_headless(&self, req: &SessionRequest) -> Result<SessionResult>;
    fn resume_headless(&self, req: &SessionRequest, session_id: &str) -> Result<SessionResult>;
    fn run_interactive(&self, req: &SessionRequest) -> Result<SessionResult>;
    fn transcript(&self, bytes: &[u8]) -> Result<Vec<Turn>>;
}

pub fn adapter(name: &str, settings: &AgentSettings) -> Result<Box<dyn AgentCli>> {
    match name {
        "claude" => Ok(Box::new(claude::Claude::new(settings))),
        "pi" => Ok(Box::new(pi::Pi::new(settings))),
        other => bail!("unknown agent CLI `{other}`; known: {}", AGENTS.join(", ")),
    }
}

pub fn transcript_turns(agent: &str, bytes: &[u8]) -> Result<Vec<Turn>> {
    adapter(agent, &AgentSettings::default())?.transcript(bytes)
}

pub fn cli_version(bin: &str) -> Result<String> {
    let output = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("cannot run `{bin} --version`"))?;
    if !output.status.success() {
        bail!(
            "`{bin} --version` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if version.is_empty() {
        bail!("`{bin} --version` printed nothing");
    }
    Ok(version)
}

pub fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from).with_context(|| format!("cannot read {}", from.display()))? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if entry.file_name() != ".git" {
                copy_dir(&entry.path(), &target)?;
            }
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

pub fn install_skills(home: &Path, skills: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut installed = Vec::new();
    for skill in skills {
        let name = skill
            .file_name()
            .with_context(|| format!("skill path {} has no name", skill.display()))?;
        let target = home.join("skills").join(name);
        copy_dir(skill, &target)?;
        installed.push(target);
    }
    Ok(installed)
}

pub fn apply_env(command: &mut Command, req: &SessionRequest) {
    command.current_dir(&req.cwd);
    for name in &req.remove_env {
        command.env_remove(name);
    }
    for (name, value) in &req.env.set {
        command.env(name, value);
    }
}

pub struct Captured {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub success: bool,
    pub started_at: String,
    pub ended_at: String,
}

pub fn run_captured(mut command: Command, bin: &str, stdin: Option<&str>) -> Result<Captured> {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let started_at = now();
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot start `{bin}`"))?;
    if let Some(text) = stdin {
        let mut pipe = child.stdin.take().context("no stdin for the agent")?;
        pipe.write_all(text.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    Ok(Captured {
        stdout: output.stdout,
        stderr: output.stderr,
        exit_code: output.status.code(),
        success: output.status.success(),
        started_at,
        ended_at: now(),
    })
}

pub struct Inherited {
    pub exit_code: Option<i32>,
    pub started_at: String,
    pub ended_at: String,
}

pub fn run_inherited(mut command: Command, bin: &str) -> Result<Inherited> {
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let started_at = now();
    let status = command
        .status()
        .with_context(|| format!("cannot start `{bin}`"))?;
    Ok(Inherited {
        exit_code: status.code(),
        started_at,
        ended_at: now(),
    })
}

// Only text blocks count. A question asked through a tool call, such as
// AskUserQuestion, is left out of grill transcripts on purpose, and so is the
// tool result that carries the human's answer (DECISIONS.md, step 3,
// decision 11).
pub fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let texts: Vec<&str> = blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect();
            if texts.is_empty() {
                None
            } else {
                Some(texts.join("\n\n"))
            }
        }
        _ => None,
    }
}

pub fn merge_turns(raw: Vec<Turn>) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for turn in raw {
        if turn.text.trim().is_empty() {
            continue;
        }
        match turns.last_mut() {
            Some(last) if last.role == turn.role => {
                last.text.push_str("\n\n");
                last.text.push_str(&turn.text);
                if turn.timestamp.is_some() {
                    last.timestamp = turn.timestamp;
                }
            }
            _ => turns.push(turn),
        }
    }
    turns
}

pub fn last_assistant_text(turns: &[Turn]) -> String {
    turns
        .iter()
        .rev()
        .find(|t| t.role == "assistant")
        .map(|t| t.text.clone())
        .unwrap_or_default()
}

pub fn json_lines(bytes: &[u8]) -> impl Iterator<Item = Value> + '_ {
    bytes
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
}
