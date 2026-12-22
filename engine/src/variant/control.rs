use anyhow::Result;

use super::rsdd::MAX_QUESTIONS;
use super::{Context, Mode, Outcome, SessionPlan, brief_body, path_text, render, stage_task};
use crate::sections::decision_section;
use crate::worktree;

pub const VARIANT: &str = "control";
pub const ROLE: &str = "control";
pub const BRIEF: &str = "eval/control-brief.md";

pub fn run(ctx: &Context) -> Result<Outcome> {
    let staging = ctx.staging(ROLE)?;
    let task_file = stage_task(ctx, &staging)?;
    let brief = ctx.freeze.read_frozen(BRIEF)?;
    let prompt = render(
        brief_body(&brief),
        &[
            ("TASK_FILE", &path_text(&task_file)),
            ("REPO_DIR", &path_text(&ctx.worktree)),
        ],
    )?;

    let session = ctx.session(SessionPlan {
        role: ROLE,
        file_suffix: Some(ROLE),
        prompt: &prompt,
        cwd: &ctx.worktree,
        staging: &staging,
        skills: &[],
        deny: &ctx.deny,
        mode: Mode::Headless,
    })?;

    // Too many questions is only recorded, never trimmed: collect counts every
    // question, extras included (DECISIONS.md, step 3, decision 14).
    let asked = decision_section(&session.final_text).blocks.len();
    let mut outcome = Outcome::default();
    outcome.add(session);
    outcome.violations = unchanged_worktree_violations(ctx, "control")?;
    if asked > MAX_QUESTIONS {
        outcome.violations.push(format!(
            "the control output has {asked} questions; at most {MAX_QUESTIONS} are allowed"
        ));
    }
    Ok(outcome)
}

pub fn unchanged_worktree_violations(ctx: &Context, who: &str) -> Result<Vec<String>> {
    let mut violations = Vec::new();
    let head = worktree::head(&ctx.worktree)?;
    let base = ctx.manifest.source.base()?;
    if head != base {
        violations.push(format!("worktree HEAD moved from {base} to {head}"));
    }
    let changes = worktree::changes(&ctx.worktree)?;
    if !changes.is_empty() {
        violations.push(format!(
            "the {who} session changed the worktree: {}",
            changes.join(", ")
        ));
    }
    Ok(violations)
}
