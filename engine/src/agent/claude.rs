use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::{
    AgentCli, AgentEnv, SessionRequest, SessionResult, Turn, apply_env, cli_version, content_text,
    install_skills, json_lines, last_assistant_text, merge_turns, run_captured, run_inherited,
};
use crate::config::AgentSettings;

const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";
const CREDENTIALS: &str = ".credentials.json";

pub struct Claude {
    bin: String,
    args: Vec<String>,
}

impl Claude {
    pub fn new(settings: &AgentSettings) -> Claude {
        Claude {
            bin: settings.bin.clone().unwrap_or_else(|| "claude".to_string()),
            args: settings.args.clone(),
        }
    }

    fn user_config_dir() -> Option<PathBuf> {
        if let Some(dir) = std::env::var_os(CONFIG_DIR_VAR).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(dir));
        }
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude"))
    }

    fn find_transcript(req: &SessionRequest, session_id: &str) -> Option<PathBuf> {
        let home = req
            .env
            .set
            .iter()
            .find(|(name, _)| name == CONFIG_DIR_VAR)
            .map(|(_, value)| PathBuf::from(value))?;
        let file_name = format!("{session_id}.jsonl");
        fs::read_dir(home.join("projects"))
            .ok()?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path().join(&file_name))
            .find(|path| path.is_file())
    }

    fn base_command(&self, req: &SessionRequest, leading: &[&str]) -> Command {
        let mut command = Command::new(&self.bin);
        command.args(leading);
        command.args(["--model", &req.model]);
        if let Some(effort) = &req.effort {
            command.args(["--effort", effort]);
        }
        for dir in &req.readable_dirs {
            command.arg("--add-dir").arg(dir);
        }
        command.args(&req.env.args);
        command.args(&self.args);
        apply_env(&mut command, req);
        command
    }

    fn headless(&self, req: &SessionRequest, session: Session) -> Result<SessionResult> {
        let (flag, requested) = match &session {
            Session::New(id) => ("--session-id", id.as_str()),
            Session::Resume(id) => ("--resume", id.as_str()),
        };
        let command = self.base_command(req, &["-p", "--output-format", "json", flag, requested]);
        let captured = run_captured(command, &self.bin, Some(&req.prompt))?;

        let parsed: Option<Value> = serde_json::from_slice(&captured.stdout).ok();
        let final_text = parsed
            .as_ref()
            .and_then(|v| v.get("result"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let reported_id = parsed
            .as_ref()
            .and_then(|v| v.get("session_id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let is_error = parsed
            .as_ref()
            .map(|v| v.get("is_error").and_then(Value::as_bool).unwrap_or(false))
            .unwrap_or(true)
            || !captured.success;
        let session_id = reported_id.unwrap_or_else(|| requested.to_string());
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

enum Session {
    New(String),
    Resume(String),
}

fn rule_path(path: &Path) -> String {
    format!("/{}/**", path.display())
}

impl AgentCli for Claude {
    fn name(&self) -> &str {
        "claude"
    }

    fn bin(&self) -> &str {
        &self.bin
    }

    fn version(&self) -> Result<String> {
        cli_version(&self.bin)
    }

    fn prepare_home(&self, home: &Path, skills: &[PathBuf], deny: &[PathBuf]) -> Result<AgentEnv> {
        fs::create_dir_all(home).with_context(|| format!("cannot create {}", home.display()))?;
        let mut notes = Vec::new();
        let mut rules = Vec::new();
        for path in deny {
            let pattern = rule_path(path);
            rules.push(format!("Read({pattern})"));
            rules.push(format!("Edit({pattern})"));
        }
        let settings = json!({ "permissions": { "deny": rules } });
        fs::write(
            home.join("settings.json"),
            serde_json::to_string_pretty(&settings)? + "\n",
        )?;
        install_skills(home, skills)?;
        match Self::user_config_dir().map(|dir| dir.join(CREDENTIALS)) {
            Some(credentials) if credentials.is_file() => {
                symlink(&credentials, home.join(CREDENTIALS))?;
                notes.push("credentials linked from the user's Claude config".to_string());
            }
            _ => notes
                .push("no Claude credentials file found; relying on the environment".to_string()),
        }
        Ok(AgentEnv {
            set: vec![(CONFIG_DIR_VAR.to_string(), home.display().to_string())],
            args: Vec::new(),
            notes,
        })
    }

    fn run_headless(&self, req: &SessionRequest) -> Result<SessionResult> {
        self.headless(req, Session::New(uuid::Uuid::new_v4().to_string()))
    }

    fn resume_headless(&self, req: &SessionRequest, session_id: &str) -> Result<SessionResult> {
        self.headless(req, Session::Resume(session_id.to_string()))
    }

    fn run_interactive(&self, req: &SessionRequest) -> Result<SessionResult> {
        let session_id = uuid::Uuid::new_v4().to_string();
        let mut command = self.base_command(req, &["--session-id", &session_id]);
        command.arg("--").arg(&req.prompt);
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
            let role = match entry.get("type").and_then(Value::as_str) {
                Some(role @ ("user" | "assistant")) => role.to_string(),
                _ => continue,
            };
            let flagged = |key: &str| entry.get(key).and_then(Value::as_bool).unwrap_or(false);
            if flagged("isSidechain") || flagged("isMeta") {
                continue;
            }
            let Some(text) = entry
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(content_text)
            else {
                continue;
            };
            if role == "user" && is_command_echo(&text) {
                continue;
            }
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

fn is_command_echo(text: &str) -> bool {
    let trimmed = text.trim_start();
    ["<command-", "<local-command-", "Caveat: The messages below"]
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}
