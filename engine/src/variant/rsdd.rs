use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};

use super::{Context, Mode, Outcome, Pending, SessionPlan, path_text, render, stage_task};
use crate::sections::{Block, decision_section};
use crate::util::{now, sha256_bytes, sha256_file, write_raw};
use crate::worktree;

pub const VARIANT: &str = "rsdd";
pub const CODER: &str = "coder";
pub const REVIEWER: &str = "reviewer";
pub const REVIEWER_RESUME: &str = "reviewer-resume";
pub const CODER_BRIEF: &str = "skills/rsdd/agents/coder.md";
pub const REVIEWER_BRIEF: &str = "eval/prompts/reviewer-v2.md";
pub const DIFF_FILE: &str = "rsdd.diff";
pub const PENDING_COMMENTS: &str = "comments";
pub const MAX_QUESTIONS: usize = 5;
pub const NO_PROTECTED_FILES: &str = "none";

pub fn run(ctx: &Context) -> Result<Outcome> {
    let staging = ctx.staging(CODER)?;
    let task_file = stage_task(ctx, &staging)?;
    let brief = ctx.freeze.read_frozen(CODER_BRIEF)?;
    let prompt = render(
        &brief,
        &[
            ("TASK_FILE", &path_text(&task_file)),
            ("REPO_DIR", &path_text(&ctx.worktree)),
            ("PROTECTED_FILES", NO_PROTECTED_FILES),
        ],
    )?;
    let coder = ctx.session(SessionPlan {
        role: CODER,
        file_suffix: Some(CODER),
        prompt: &prompt,
        cwd: &ctx.worktree,
        staging: &staging,
        skills: &[],
        deny: &ctx.deny,
        mode: Mode::Headless,
    })?;
    let reply = coder.final_text.trim().to_string();
    let coder_failed = coder.record.is_error;
    let mut outcome = Outcome::default();
    outcome.add(coder);
    if coder_failed {
        return Ok(outcome);
    }

    let head = worktree::head(&ctx.worktree)?;
    let base = ctx.manifest.source.base()?;
    if head != base {
        outcome.violations.push(format!(
            "the coder moved the worktree HEAD from {base} to {head}"
        ));
    }
    let diff = worktree::capture_diff(&ctx.worktree, base)?;
    let sha256 = write_raw(&ctx.raw.join(DIFF_FILE), &diff)?;
    outcome.files.push(super::FileRecord {
        file: DIFF_FILE.to_string(),
        sha256,
    });

    if reply.starts_with("blocked") {
        outcome.failure = Some(format!("the coder replied `{reply}`"));
        return Ok(outcome);
    }
    if reply != "done" {
        outcome
            .violations
            .push(format!("the coder replied `{reply}` instead of `done`"));
    }

    let comments = added_comments(&String::from_utf8_lossy(&diff));
    if !comments.is_empty() {
        outcome.pending = Some(Pending {
            kind: PENDING_COMMENTS.to_string(),
            details: comments,
            since: now(),
        });
        return Ok(outcome);
    }

    let review = review(ctx)?;
    outcome.sessions.extend(review.sessions);
    outcome.files.extend(review.files);
    outcome.violations.extend(review.violations);
    Ok(outcome)
}

pub fn check_resume(ctx: &Context, pending: &Pending) -> Result<()> {
    if pending.kind != PENDING_COMMENTS {
        bail!("unknown pending question `{}`", pending.kind);
    }
    let recorded = sha256_file(&ctx.raw.join(DIFF_FILE))?;
    let current = worktree::capture_diff(&ctx.worktree, ctx.manifest.source.base()?)?;
    if sha256_bytes(&current) != recorded {
        bail!(
            "the rsdd worktree {} no longer matches raw/{DIFF_FILE}; it must stay as the coder left it",
            ctx.worktree.display()
        );
    }
    Ok(())
}

pub fn resume(ctx: &Context) -> Result<Outcome> {
    review(ctx)
}

fn review(ctx: &Context) -> Result<Outcome> {
    let staging = ctx.staging(REVIEWER)?;
    let task_file = stage_task(ctx, &staging)?;
    let diff_file = staging.join("diff.patch");
    fs::copy(ctx.raw.join(DIFF_FILE), &diff_file)
        .with_context(|| format!("cannot stage {}", diff_file.display()))?;
    let mut deny = ctx.deny.clone();
    deny.push(ctx.layout.staging(&ctx.manifest.id, ctx.variant, CODER));

    let brief = ctx.freeze.read_frozen(REVIEWER_BRIEF)?;
    let prompt = render(
        &brief,
        &[
            ("TASK_FILE", &path_text(&task_file)),
            ("DIFF_FILE", &path_text(&diff_file)),
            ("REPO_DIR", &path_text(&ctx.worktree)),
        ],
    )?;
    let reviewer = ctx.session(SessionPlan {
        role: REVIEWER,
        file_suffix: Some(REVIEWER),
        prompt: &prompt,
        cwd: &ctx.worktree,
        staging: &staging,
        skills: &[],
        deny: &deny,
        mode: Mode::Headless,
    })?;
    let mut outcome = Outcome::default();
    let failed = reviewer.record.is_error;
    let first = review_violations(&reviewer.final_text);
    let session_id = reviewer.record.id.clone();
    let env = reviewer.env.clone();
    outcome.add(reviewer);

    if !failed && !first.is_empty() {
        outcome.violations.push(format!(
            "the reviewer output broke the rules and was sent back once: {}",
            first.join("; ")
        ));
        let prompt = resume_prompt(&first);
        let resumed = ctx.session(SessionPlan {
            role: REVIEWER_RESUME,
            file_suffix: Some(REVIEWER_RESUME),
            prompt: &prompt,
            cwd: &ctx.worktree,
            staging: &staging,
            skills: &[],
            deny: &deny,
            mode: Mode::Resume {
                session_id: &session_id,
                env: &env,
            },
        })?;
        let second = review_violations(&resumed.final_text);
        if !resumed.record.is_error && !second.is_empty() {
            outcome.violations.push(format!(
                "the reviewer output still breaks the rules after it was sent back: {}",
                second.join("; ")
            ));
        }
        outcome.add(resumed);
    }

    let after = worktree::capture_diff(&ctx.worktree, ctx.manifest.source.base()?)?;
    if sha256_bytes(&after) != sha256_file(&ctx.raw.join(DIFF_FILE))? {
        outcome
            .violations
            .push("the reviewer changed the rsdd worktree".to_string());
    }
    Ok(outcome)
}

pub fn resume_prompt(violations: &[String]) -> String {
    let mut text = String::from("Your review breaks the output rules of your brief:\n\n");
    for violation in violations {
        text.push_str(&format!("- {violation}\n"));
    }
    text.push_str("\nReturn the whole review again, corrected, in the required format.\n");
    text
}

pub fn review_violations(text: &str) -> Vec<String> {
    review_violations_within(text, MAX_QUESTIONS)
}

pub fn review_violations_within(text: &str, limit: usize) -> Vec<String> {
    decision_violations(text, limit, "Now", "Keep", true)
}

/// `now` and `keep` are the labels of the current behaviour and of the option
/// that leaves it. `located` asks for a `path:line` in the first.
pub fn decision_violations(
    text: &str,
    limit: usize,
    now: &str,
    keep: &str,
    located: bool,
) -> Vec<String> {
    let section = decision_section(text);
    if !section.found {
        return vec!["the output has no `## Decisions to confirm` section".to_string()];
    }
    let mut violations = Vec::new();
    if section.blocks.is_empty() {
        if !section.says_no_decisions() {
            violations.push(
                "the `Decisions to confirm` section has no numbered questions and does not say that no important decisions were found"
                    .to_string(),
            );
        }
        return violations;
    }
    // Past the limit the reviewer is sent back once; if it still asks too many,
    // the violation is recorded and collect counts them all (DECISIONS.md,
    // step 3, decision 14).
    if section.blocks.len() > limit {
        violations.push(format!(
            "{} questions; at most {limit} are allowed",
            section.blocks.len()
        ));
    }
    for (index, block) in section.blocks.iter().enumerate() {
        let expected = index as u32 + 1;
        if block.number != Some(expected) {
            violations.push(format!(
                "question `{}` should be numbered {expected}",
                block.title
            ));
        }
        violations.extend(
            block_violations(block, now, keep, located)
                .into_iter()
                .map(|v| format!("question {expected}: {v}")),
        );
    }
    violations
}

fn field_line<'a>(block: &'a Block, label: &str) -> Option<&'a str> {
    let marker = format!("**{label}:**");
    block.text.lines().find(|line| line.contains(&marker))
}

fn has_location(line: &str) -> bool {
    line.split(|c: char| c.is_whitespace() || matches!(c, '`' | '(' | ')' | ',' | ';'))
        .any(|word| {
            let mut parts = word.rsplitn(2, ':');
            let tail = parts.next().unwrap_or_default();
            let head = parts.next().unwrap_or_default();
            let line_part = tail.split(['-', '–']).next().unwrap_or_default();
            !head.is_empty()
                && !line_part.is_empty()
                && line_part.chars().all(|c| c.is_ascii_digit())
        })
}

fn block_violations(block: &Block, now: &str, keep: &str, located: bool) -> Vec<String> {
    let mut violations = Vec::new();
    match field_line(block, now) {
        None => violations.push(format!("no **{now}:** line")),
        Some(line) if located && !has_location(line) => {
            violations.push(format!("the **{now}:** line gives no `path:line` location"))
        }
        Some(_) => {}
    }
    for label in ["Risk", "Question", "Options", keep, "A"] {
        if field_line(block, label).is_none() {
            violations.push(format!("no **{label}:** line"));
        }
    }
    let known = [now, "Risk", "Question", "Options", keep, "A", "B"];
    for line in block.text.lines() {
        let rest = line.trim_start();
        let Some(after) = rest
            .strip_prefix("- **")
            .or_else(|| rest.strip_prefix("* **"))
        else {
            continue;
        };
        let Some(end) = after.find(":**") else {
            continue;
        };
        let label = &after[..end];
        if !known.contains(&label) {
            violations.push(format!("unexpected item **{label}:**"));
        }
    }
    violations
}

pub fn added_comments(diff: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut file: Option<String> = None;
    let mut new_line = 0usize;
    for line in diff.lines() {
        if let Some(path) = line.strip_prefix("+++ ") {
            file = path
                .strip_prefix("b/")
                .map(str::to_string)
                .filter(|_| path != "/dev/null");
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("diff --git") {
            continue;
        }
        if let Some(header) = line.strip_prefix("@@ ") {
            new_line = hunk_start(header).unwrap_or(1);
            continue;
        }
        let Some(path) = &file else {
            continue;
        };
        if let Some(added) = line.strip_prefix('+') {
            if let Some(tokens) = comment_tokens(path)
                && has_comment(added, path, tokens)
            {
                found.push(format!("{path}:{new_line}: {}", added.trim()));
            }
            new_line += 1;
        } else if line.starts_with(' ') {
            new_line += 1;
        }
    }
    found
}

fn hunk_start(header: &str) -> Option<usize> {
    let plus = header
        .split_whitespace()
        .find(|part| part.starts_with('+'))?;
    plus[1..].split(',').next()?.parse().ok()
}

const C_LIKE: &[&str] = &["//", "/*"];
const HASH: &[&str] = &["#"];
const PYTHON: &[&str] = &["#", "\"\"\"", "'''"];
const DASHES: &[&str] = &["--"];
const MARKUP: &[&str] = &["<!--"];
const CSS: &[&str] = &["/*"];
const LISP: &[&str] = &[";"];

fn comment_tokens(path: &str) -> Option<&'static [&'static str]> {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if matches!(
        name.as_str(),
        "Makefile" | "Dockerfile" | "Rakefile" | "Gemfile"
    ) {
        return Some(HASH);
    }
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())?;
    let tokens = match ext.as_str() {
        "rs" | "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "java" | "kt" | "kts"
        | "scala" | "go" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "cs" | "swift"
        | "dart" | "php" | "groovy" | "gradle" | "proto" | "zig" | "v" | "sol" => C_LIKE,
        "py" | "pyi" => PYTHON,
        "rb" | "sh" | "bash" | "zsh" | "fish" | "pl" | "pm" | "r" | "yaml" | "yml" | "toml"
        | "ex" | "exs" | "nim" | "ps1" | "cfg" | "conf" | "tf" | "cmake" | "jl" | "cr" => HASH,
        "sql" | "lua" | "hs" | "elm" | "ada" => DASHES,
        "html" | "htm" | "xml" | "vue" | "svelte" | "svg" => MARKUP,
        "css" | "scss" | "less" => CSS,
        "clj" | "cljs" | "el" | "lisp" | "scm" | "ini" => LISP,
        _ => return None,
    };
    Some(tokens)
}

fn has_comment(line: &str, path: &str, tokens: &[&str]) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("#!") || (path.ends_with(".rs") && trimmed.starts_with("#[")) {
        return false;
    }
    for token in tokens {
        if trimmed.starts_with(token) {
            return true;
        }
        if token.starts_with(['"', '\'']) {
            continue;
        }
        let mut search = 0;
        while let Some(found) = line[search..].find(token) {
            let at = search + found;
            if at > 0 && line[..at].ends_with(char::is_whitespace) && outside_quotes(&line[..at]) {
                return true;
            }
            search = at + token.len();
        }
    }
    false
}

fn outside_quotes(prefix: &str) -> bool {
    let doubles = prefix.matches('"').count() - prefix.matches("\\\"").count();
    let singles = prefix.matches('\'').count() - prefix.matches("\\'").count();
    let backticks = prefix.matches('`').count();
    doubles.is_multiple_of(2) && singles.is_multiple_of(2) && backticks.is_multiple_of(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = "## Decisions to confirm\n\n### 1. Retention\n- **Now:** forever (`src/a.rs:12`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** k — k\n  - **A:** a — a\n  - **B:** b — b\n\n## Noticed, not asked\n- **Style:** fine\n";

    #[test]
    fn valid_review_and_no_decisions_pass() {
        assert!(review_violations(VALID).is_empty());
        assert!(
            review_violations(
                "## Decisions to confirm\n\nNo important decisions were found that the task left open.\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn review_rules_are_checked() {
        assert_eq!(review_violations("nothing").len(), 1);
        let six: String = (1..=6)
            .map(|n| VALID.replace("### 1.", &format!("### {n}.")))
            .map(|v| {
                v.split("## Noticed")
                    .next()
                    .unwrap()
                    .replace("## Decisions to confirm\n", "")
            })
            .collect();
        let text = format!("## Decisions to confirm\n{six}");
        let violations = review_violations(&text);
        assert!(
            violations.iter().any(|v| v.contains("at most 5")),
            "{violations:?}"
        );
        let missing = VALID
            .replace("(`src/a.rs:12`)", "")
            .replace("- **Risk:** r\n", "");
        let violations = review_violations(&missing);
        assert!(
            violations.iter().any(|v| v.contains("path:line")),
            "{violations:?}"
        );
        assert!(
            violations.iter().any(|v| v.contains("**Risk:**")),
            "{violations:?}"
        );
    }

    #[test]
    fn comments_are_found_in_added_lines_only() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +10,3 @@\n fn a() {}\n-// old comment\n+let url = \"http://x\";\n+let y = 1; // why\n+#[derive(Debug)]\ndiff --git a/run.py b/run.py\n--- /dev/null\n+++ b/run.py\n@@ -0,0 +1,3 @@\n+#!/usr/bin/env python3\n+x = \"#\"\n+    \"\"\"Docstring.\"\"\"\ndiff --git a/notes.md b/notes.md\n+++ b/notes.md\n@@ -0,0 +1 @@\n+# Heading\n";
        let found = added_comments(diff);
        assert_eq!(
            found,
            [
                "src/a.rs:12: let y = 1; // why",
                "run.py:3: \"\"\"Docstring.\"\"\""
            ]
        );
    }
}
