use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

use super::control::unchanged_worktree_violations;
use super::{Context, Mode, Outcome, SessionPlan, brief_body, path_text, render, stage_task};
use crate::freeze::Freeze;
use crate::util::git;

pub const VARIANT: &str = "grill";
pub const ROLE: &str = "grill";
pub const PROMPT: &str = "eval/prompts/grill.md";
pub const SKILL_DIRS: &[&str] = &[
    "skills/productivity/grill-me",
    "skills/productivity/grilling",
];

pub fn check_skills(freeze: &Freeze) -> Result<Vec<PathBuf>> {
    let frozen = freeze
        .grill_skills
        .as_ref()
        .context("freeze.json records no grill_skills; the grill variant cannot run")?;
    let commit = git(&frozen.path, &["rev-parse", "HEAD"])?;
    if commit != frozen.commit {
        bail!(
            "the grill-me skills at {} are at {commit}, not at the frozen commit {}",
            frozen.path.display(),
            frozen.commit
        );
    }
    skill_dirs(&frozen.path)
}

/// The skill directories in a clean checkout of the skills repository.
pub fn skill_dirs(path: &Path) -> Result<Vec<PathBuf>> {
    let mut status_args = vec!["status", "--porcelain=v1", "--untracked-files=all", "--"];
    status_args.extend(SKILL_DIRS.iter().copied());
    let dirty = git(path, &status_args)?;
    if !dirty.trim().is_empty() {
        bail!(
            "the grill-me skills at {} have uncommitted changes: {}",
            path.display(),
            dirty.lines().collect::<Vec<_>>().join(", ")
        );
    }
    let mut dirs = Vec::new();
    for rel in SKILL_DIRS {
        let dir = path.join(rel);
        if !dir.join("SKILL.md").is_file() {
            bail!("{} has no SKILL.md", dir.display());
        }
        dirs.push(dir);
    }
    Ok(dirs)
}

pub fn run(ctx: &Context) -> Result<Outcome> {
    let skills = check_skills(ctx.freeze)?;
    let staging = ctx.staging(ROLE)?;
    let task_file = stage_task(ctx, &staging)?;
    let template = ctx.freeze.read_frozen(PROMPT)?;
    let prompt = render(
        brief_body(&template),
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
        skills: &skills,
        deny: &ctx.deny,
        mode: Mode::Interactive,
    })?;

    let mut outcome = Outcome::default();
    if session.record.transcript.is_none() {
        outcome.failure = Some(
            "the grill session left no native transcript; its questions cannot be collected"
                .to_string(),
        );
    }
    outcome.add(session);
    outcome.violations = unchanged_worktree_violations(ctx, "grill")?;
    Ok(outcome)
}
