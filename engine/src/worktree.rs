use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::util::git;

pub fn ensure(repo: &Path, path: &Path, base: &str) -> Result<()> {
    if path.exists() {
        let top = git(path, &["rev-parse", "--show-toplevel"])?;
        if Path::new(&top).canonicalize()? != path.canonicalize()? {
            bail!("{} exists but is not a git worktree", path.display());
        }
    } else {
        let parent = path.parent().context("worktree path has no parent")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
        let target = path.to_str().context("worktree path is not valid UTF-8")?;
        git(repo, &["worktree", "add", "--detach", target, base])?;
    }
    let head = head(path)?;
    if head != base {
        bail!(
            "worktree {} is at {head}, not at the base commit {base}",
            path.display()
        );
    }
    let changes = changes(path)?;
    if !changes.is_empty() {
        bail!(
            "worktree {} is not clean: {}",
            path.display(),
            changes.join(", ")
        );
    }
    Ok(())
}

pub fn head(path: &Path) -> Result<String> {
    git(path, &["rev-parse", "HEAD"])
}

pub fn changes(path: &Path) -> Result<Vec<String>> {
    Ok(
        git(path, &["status", "--porcelain=v1", "--untracked-files=all"])?
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

pub fn resolve_commit(repo: &Path, rev: &str) -> Result<String> {
    let spec = format!("{rev}^{{commit}}");
    git(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .with_context(|| format!("`{rev}` is not a commit in {}", repo.display()))
}

pub fn repo_toplevel(path: &Path) -> Result<String> {
    git(path, &["rev-parse", "--show-toplevel"])
        .with_context(|| format!("{} is not a git repository", path.display()))
}

fn git_bytes(dir: &Path, args: &[&str], ok_codes: &[i32]) -> Result<Vec<u8>> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .with_context(|| format!("cannot run git in {}", dir.display()))?;
    let code = output.status.code().unwrap_or(-1);
    if !ok_codes.contains(&code) {
        bail!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

pub fn capture_diff(path: &Path, base: &str) -> Result<Vec<u8>> {
    let mut diff = Vec::new();
    let tracked = git_bytes(path, &["diff", "--name-only", "-z", base], &[0])?;
    let tracked: Vec<String> = split_nul(&tracked);
    if !tracked.is_empty() {
        let mut args = vec!["diff", "--no-color", "--no-ext-diff", base, "--"];
        args.extend(tracked.iter().map(String::as_str));
        diff.extend(git_bytes(path, &args, &[0])?);
    }
    let untracked = git_bytes(
        path,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        &[0],
    )?;
    for file in split_nul(&untracked) {
        diff.extend(git_bytes(
            path,
            &[
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-index",
                "--",
                "/dev/null",
                &file,
            ],
            &[0, 1],
        )?);
    }
    Ok(diff)
}

fn split_nul(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).to_string())
        .collect()
}
