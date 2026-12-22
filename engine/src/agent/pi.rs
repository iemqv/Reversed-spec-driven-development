use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::Value;

use super::{
    AgentCli, AgentEnv, SessionRequest, SessionResult, Turn, apply_env, cli_version, content_text,
    install_skills, json_lines, last_assistant_text, merge_turns, run_captured, run_inherited,
};
use crate::config::AgentSettings;

const AGENT_DIR_VAR: &str = "PI_CODING_AGENT_DIR";
const LINKED_FILES: &[&str] = &["auth.json", "models.json"];
const SESSION_DIR: &str = "sessions";

pub struct Pi {
    bin: String,
    args: Vec<String>,
    provider: Option<String>,
}

impl Pi {
    pub fn new(settings: &AgentSettings) -> Pi {
        Pi {
            bin: settings.bin.clone().unwrap_or_else(|| "pi".to_string()),
            args: settings.args.clone(),
            provider: settings.provider.clone(),
        }
    }

    fn user_agent_dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os(AGENT_DIR_VAR).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(dir));
        }
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".pi/agent"))
    }

    fn session_dir(req: &SessionRequest) -> Option<PathBuf> {
        req.env
            .args
            .windows(2)
            .find(|pair| pair[0] == "--session-dir")
            .map(|pair| PathBuf::from(&pair[1]))
    }

    fn find_transcript(req: &SessionRequest, session_id: &str) -> Option<PathBuf> {
        let dir = Self::session_dir(req)?;
        let suffix = format!("_{session_id}.jsonl");
        let exact = format!("{session_id}.jsonl");
        find_file(&dir, &|name: &str| name.ends_with(&suffix) || name == exact)
    }

    fn command(&self, req: &SessionRequest, leading: &[&str], session_id: &str) -> Command {
        let mut command = Command::new(&self.bin);
        command.args(leading);
        if let Some(provider) = &self.provider {
            command.args(["--provider", provider]);
        }
        command.args(["--model", &req.model]);
        if let Some(effort) = &req.effort {
            command.args(["--thinking", effort]);
        }
        command.args(["--session-id", session_id]);
        command.args(&req.env.args);
        command.args(&self.args);
        command.arg("--").arg(&req.prompt);
        apply_env(&mut command, req);
        command
    }

    fn headless(&self, req: &SessionRequest, session_id: &str) -> Result<SessionResult> {
        let command = self.command(req, &["-p", "--mode", "json"], session_id);
        let captured = run_captured(command, &self.bin, None)?;
        let mut reported_id = None;
        let mut last_assistant: Option<Value> = None;
        for event in json_lines(&captured.stdout) {
            match event.get("type").and_then(Value::as_str) {
                Some("session") => {
                    reported_id = event.get("id").and_then(Value::as_str).map(str::to_string);
                }
                Some("message_end") => {
                    if let Some(message) = event.get("message")
                        && message.get("role").and_then(Value::as_str) == Some("assistant")
                    {
                        last_assistant = Some(message.clone());
                    }
                }
                _ => {}
            }
        }
        let final_text = last_assistant
            .as_ref()
            .and_then(|m| m.get("content"))
            .and_then(content_text)
            .unwrap_or_default();
        let stop = last_assistant
            .as_ref()
            .and_then(|m| m.get("stopReason"))
            .and_then(Value::as_str);
        let is_error = !captured.success
            || last_assistant.is_none()
            || matches!(stop, Some("error" | "aborted"));
        let session_id = reported_id.unwrap_or_else(|| session_id.to_string());
        let native_transcript = Self::find_transcript(req, &session_id);
        Ok(SessionResult {
            session_id,
            final_text,
            is_error,
            native_transcript,
            stdout: Some(captured.stdout),
            stderr: Some(captured.stderr),
            started_at: captured.started_at,
            ended_at: captured.ended_at,
            exit_code: captured.exit_code,
        })
    }
}

fn find_file(dir: &Path, matches: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let kind = entry.file_type().ok()?;
        if kind.is_dir() {
            if let Some(found) = find_file(&path, matches) {
                return Some(found);
            }
        } else if kind.is_file() && matches(&entry.file_name().to_string_lossy()) {
            return Some(path);
        }
    }
    None
}

impl AgentCli for Pi {
    fn name(&self) -> &str {
        "pi"
    }

    fn bin(&self) -> &str {
        &self.bin
    }

    fn version(&self) -> Result<String> {
        cli_version(&self.bin)
    }

    fn prepare_home(&self, home: &Path, skills: &[PathBuf], deny: &[PathBuf]) -> Result<AgentEnv> {
        fs::create_dir_all(home).with_context(|| format!("cannot create {}", home.display()))?;
        let sessions = home.join(SESSION_DIR);
        fs::create_dir_all(&sessions)?;
        let mut notes = Vec::new();
        if !deny.is_empty() {
            notes.push(
                "pi has no read-deny rules; blindness relies on the denied paths never being passed to the agent"
                    .to_string(),
            );
        }
        let user_dir = Self::user_agent_dir();
        for name in LINKED_FILES {
            match user_dir.as_ref().map(|dir| dir.join(name)) {
                Some(source) if source.is_file() => {
                    symlink(&source, home.join(name))?;
                    notes.push(format!("{name} linked from the user's pi config"));
                }
                _ => notes.push(format!("no {name} in the user's pi config")),
            }
        }
        let installed = install_skills(home, skills)?;
        let mut args = vec![
            "--agent-dir".to_string(),
            home.display().to_string(),
            "--session-dir".to_string(),
            sessions.display().to_string(),
            "--no-skills".to_string(),
            "--no-extensions".to_string(),
            "--no-prompt-templates".to_string(),
        ];
        for skill in installed {
            args.push("--skill".to_string());
            args.push(skill.display().to_string());
        }
        Ok(AgentEnv {
            set: Vec::new(),
            args,
            notes,
        })
    }

    fn run_headless(&self, req: &SessionRequest) -> Result<SessionResult> {
        self.headless(req, &uuid::Uuid::new_v4().to_string())
    }

    fn resume_headless(&self, req: &SessionRequest, session_id: &str) -> Result<SessionResult> {
        self.headless(req, session_id)
    }

    fn run_interactive(&self, req: &SessionRequest) -> Result<SessionResult> {
        let session_id = uuid::Uuid::new_v4().to_string();
        let command = self.command(req, &[], &session_id);
        let finished = run_inherited(command, &self.bin)?;
        let native_transcript = Self::find_transcript(req, &session_id);
        let final_text = match &native_transcript {
            Some(path) => last_assistant_text(&self.transcript(&fs::read(path)?)?),
            None => String::new(),
        };
        Ok(SessionResult {
            session_id,
            final_text,
            // An interactive session is finished once its transcript exists,
            // whatever the exit code: a partial interview is final and cannot be
            // retried (DECISIONS.md, step 3, decision 12).
            is_error: native_transcript.is_none(),
            native_transcript,
            stdout: None,
            stderr: None,
            started_at: finished.started_at,
            ended_at: finished.ended_at,
            exit_code: finished.exit_code,
        })
    }

    fn transcript(&self, bytes: &[u8]) -> Result<Vec<Turn>> {
        let mut turns = Vec::new();
        for entry in json_lines(bytes) {
            if entry.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            let Some(message) = entry.get("message") else {
                continue;
            };
            let role = match message.get("role").and_then(Value::as_str) {
                Some(role @ ("user" | "assistant")) => role.to_string(),
                _ => continue,
            };
            let Some(text) = message.get("content").and_then(content_text) else {
                continue;
            };
            turns.push(Turn {
                role,
                text,
                timestamp: entry
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
        Ok(merge_turns(turns))
    }
}
