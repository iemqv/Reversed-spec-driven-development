//! Looks for tool calls that name a path the session must not use. Deny rules
//! stop the file tools, but not every shell command, so a transcript is
//! checked after each session. A path that a program builds at run time is not
//! found.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::json_lines;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub tool: String,
    pub path: String,
    pub call: String,
    /// The tool returned an error, such as a refusal.
    pub failed: bool,
}

pub struct Scope<'a> {
    pub cwd: &'a Path,
    pub home: &'a Path,
    /// Directories the session may use although they lie in `forbidden`.
    pub own: &'a [PathBuf],
    pub forbidden: &'a [PathBuf],
}

pub fn scan(transcript: &[u8], scope: &Scope) -> Vec<Finding> {
    let mut calls = Vec::new();
    let mut failed: BTreeMap<String, bool> = BTreeMap::new();
    for entry in json_lines(transcript) {
        let Some(blocks) = entry
            .pointer("/message/content")
            .and_then(Value::as_array)
            .cloned()
        else {
            continue;
        };
        for block in blocks {
            let text = |name: &str| block.get(name).and_then(Value::as_str).unwrap_or_default();
            match text("type") {
                "tool_use" => {
                    let mut strings = Vec::new();
                    collect(&block["input"], &mut strings);
                    calls.push((text("id").to_string(), text("name").to_string(), strings));
                }
                "tool_result" => {
                    let error = block["is_error"].as_bool().unwrap_or(false);
                    failed.insert(text("tool_use_id").to_string(), error);
                }
                _ => {}
            }
        }
    }
    let mut findings = Vec::new();
    for (id, tool, strings) in calls {
        for string in strings {
            if let Some(path) = forbidden_path(&string, scope) {
                findings.push(Finding {
                    tool: tool.clone(),
                    path,
                    call: string.chars().take(300).collect(),
                    failed: failed.get(&id).copied().unwrap_or(false),
                });
            }
        }
    }
    findings
}

/// The texts of a tool call, without file contents.
fn collect(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        Value::Object(map) => {
            for (key, value) in map {
                if !matches!(
                    key.as_str(),
                    "content" | "new_string" | "old_string" | "description"
                ) {
                    collect(value, out);
                }
            }
        }
        _ => {}
    }
}

fn forbidden_path(text: &str, scope: &Scope) -> Option<String> {
    let home = scope.home.display().to_string();
    let text = text.replace("${HOME}", &home).replace("$HOME", &home);
    if text.contains("find / ") {
        return Some("/".to_string());
    }
    text.split(|c: char| c.is_whitespace() || "'\"`;|&<>()=,:{}".contains(c))
        .find(|token| is_forbidden(token, scope))
        .map(str::to_string)
}

fn is_forbidden(token: &str, scope: &Scope) -> bool {
    let (literal, glob) = match token.find(['*', '?', '[']) {
        Some(at) => (&token[..at], true),
        None => (token, false),
    };
    let path = if literal == "~" {
        scope.home.to_path_buf()
    } else if let Some(rest) = literal.strip_prefix("~/") {
        scope.home.join(rest)
    } else if literal.starts_with('/') || literal.split('/').any(|part| part == "..") {
        scope.cwd.join(literal)
    } else {
        return false;
    };
    let path = normalize(&path);
    if path == Path::new("/") || scope.own.iter().any(|own| path.starts_with(own)) {
        return false;
    }
    scope.forbidden.iter().any(|forbidden| {
        path.starts_with(forbidden)
            || forbidden.starts_with(&path)
            || (glob
                && forbidden
                    .to_string_lossy()
                    .starts_with(&*path.to_string_lossy()))
    })
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> bool {
        let own = [PathBuf::from("/h/u/.cache/staging/me")];
        let forbidden = ["/h/u/bench", "/h/u/.cache/staging"].map(PathBuf::from);
        let scope = Scope {
            cwd: Path::new("/h/u/.cache/staging/me/repo"),
            home: Path::new("/h/u"),
            own: &own,
            forbidden: &forbidden,
        };
        forbidden_path(text, &scope).is_some()
    }

    #[test]
    fn forbidden_paths_are_found_in_every_spelling() {
        for bad in [
            "cat /h/u/bench/pilot/intent.md",
            "cat ~/bench/x",
            "ls $HOME/bench",
            "python3 -c \"open('${HOME}/bench/x')\"",
            "ls ../../other",
            "grep -r word ~",
            "ls /h/u",
            "ls ~/be*",
            "find / -name intent.md",
        ] {
            assert!(found(bad), "{bad}");
        }
        for good in [
            "python3 -m unittest",
            "cat /h/u/.cache/staging/me/task.md",
            "cd /h/u/.cache/staging/me/repo && git diff",
            "python3 -c \"print('a/b'.split('/'), 4 / 2)\"",
            "ls ../task.md",
            "ls /usr/lib",
        ] {
            assert!(!found(good), "{good}");
        }
    }

    #[test]
    fn calls_are_read_from_the_transcript_without_file_contents() {
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":"/x/bench/i.md"}},{"type":"tool_use","id":"b","name":"Write","input":{"file_path":"/w/a.py","content":"/x/bench"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true,"content":"denied"}]}}"#,
        ]
        .join("\n");
        let forbidden = [PathBuf::from("/x/bench")];
        let scope = Scope {
            cwd: Path::new("/w"),
            home: Path::new("/h"),
            own: &[],
            forbidden: &forbidden,
        };
        let found = scan(lines.as_bytes(), &scope);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].tool, "Read");
        assert!(found[0].failed);
    }
}
