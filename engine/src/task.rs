use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::blind::{self, BlindRecord};
use crate::config::Layout;
use crate::freeze::Freeze;
use crate::import::ImportRecord;
use crate::llm::LlmAttempt;
use crate::mark::{self, MarkingRecord};
use crate::report::ReportRecord;
use crate::score;
use crate::util::{
    TOOL_VERSION, git, now, read_json, sha256_file, validate_id, write_json, write_raw,
};
use crate::worktree;

pub const MANIFEST: &str = "task.json";
pub const TASK_TEXT: &str = "public/task.md";
pub const REFERENCE: &str = "sealed/reference.md";

pub const VARIANTS: &[&str] = &["grill", "control", "rsdd"];

const ORDER_TABLE: [[&str; 3]; 5] = [
    ["grill", "rsdd", "control"],
    ["rsdd", "control", "grill"],
    ["control", "grill", "rsdd"],
    ["grill", "control", "rsdd"],
    ["rsdd", "grill", "control"],
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub id: String,
    pub index: u32,
    pub created_at: String,
    pub source: Source,
    pub tool: ToolInfo,
    pub variant_order: Vec<String>,
    pub actual_order: Vec<String>,
    pub runs: BTreeMap<String, VariantRuns>,
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub llm: BTreeMap<String, Vec<LlmAttempt>>,
    #[serde(default)]
    pub blind: Option<BlindRecord>,
    #[serde(default)]
    pub marking: Option<MarkingRecord>,
    #[serde(default)]
    pub report: Option<ReportRecord>,
    #[serde(default)]
    pub import: Option<ImportRecord>,
    #[serde(default)]
    pub cleaned: Option<CleanRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanRecord {
    pub cleaned_at: String,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub kind: String,
    pub repo: Option<PathBuf>,
    pub base: Option<String>,
    pub base_rev: Option<String>,
}

impl Source {
    pub fn repo(&self) -> Result<&Path> {
        self.repo
            .as_deref()
            .context("the task records no target repository")
    }

    pub fn base(&self) -> Result<&str> {
        self.base
            .as_deref()
            .context("the task records no base commit")
    }

    pub fn base_text(&self) -> &str {
        self.base.as_deref().unwrap_or("not recorded")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInfo {
    pub version: String,
    pub rsdd_commit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunState {
    Running,
    Done,
    Failed,
    NeedsHuman,
}

impl RunState {
    pub fn describe(self) -> &'static str {
        match self {
            RunState::Running => "running or interrupted",
            RunState::Done => "done",
            RunState::Failed => "failed",
            RunState::NeedsHuman => "waiting for the human",
        }
    }
}

// Every attempt of a variant is kept (DECISIONS.md, step 2, decision 8): a
// failed or interrupted run is retried as a new attempt in its own directory,
// and the report counts retries as a threat to validity.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VariantRuns {
    pub attempts: Vec<RunRecord>,
}

impl VariantRuns {
    pub fn current(&self) -> Option<&RunRecord> {
        self.attempts.last()
    }

    pub fn current_mut(&mut self) -> Option<&mut RunRecord> {
        self.attempts.last_mut()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub attempt: u32,
    pub dir: String,
    pub state: RunState,
    pub position: usize,
    pub out_of_order: bool,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

pub const QUESTIONS: &str = "questions.json";
pub const TRANSCRIPT: &str = "transcript.jsonl";

pub fn attempt_dir(variant: &str, attempt: u32) -> String {
    format!("runs/{variant}/{attempt:03}")
}

pub fn order_for(index: u32) -> Vec<String> {
    let row = ((index as usize).saturating_sub(1)) % ORDER_TABLE.len();
    ORDER_TABLE[row].iter().map(|s| s.to_string()).collect()
}

pub fn validate_variant(variant: &str) -> Result<()> {
    if !VARIANTS.contains(&variant) {
        bail!(
            "unknown variant `{variant}`; known: {}",
            VARIANTS.join(", ")
        );
    }
    Ok(())
}

pub struct InitArgs<'a> {
    pub id: &'a str,
    pub repo: &'a Path,
    pub base: &'a str,
    pub task: &'a Path,
    pub reference: &'a Path,
}

pub fn init(layout: &Layout, freeze: &Freeze, args: InitArgs) -> Result<Manifest> {
    validate_id(args.id, "task id")?;
    let reference = fs::read(args.reference).with_context(|| {
        format!(
            "cannot read the reference list {}",
            args.reference.display()
        )
    })?;
    if String::from_utf8_lossy(&reference).trim().is_empty() {
        bail!(
            "the reference list {} is empty; write it before starting the task",
            args.reference.display()
        );
    }
    let task_text = fs::read(args.task)
        .with_context(|| format!("cannot read the task text {}", args.task.display()))?;
    if String::from_utf8_lossy(&task_text).trim().is_empty() {
        bail!("the task text {} is empty", args.task.display());
    }
    let repo = PathBuf::from(worktree::repo_toplevel(args.repo)?).canonicalize()?;
    layout.refuse_root_inside(&repo, "target repository")?;
    layout.refuse_root_inside(&freeze.rsdd_repo, "RSDD repository")?;
    let base = worktree::resolve_commit(&repo, args.base)?;

    let dir = layout.task_dir(args.id);
    if dir.exists() {
        bail!("task {} already exists at {}", args.id, dir.display());
    }
    let index = next_index(layout)?;
    fs::create_dir_all(dir.join("public"))?;
    fs::create_dir_all(dir.join("sealed"))?;
    fs::create_dir_all(dir.join("runs"))?;

    let mut files = BTreeMap::new();
    files.insert(
        TASK_TEXT.to_string(),
        write_raw(&dir.join(TASK_TEXT), &task_text)?,
    );
    files.insert(
        REFERENCE.to_string(),
        write_raw(&dir.join(REFERENCE), &reference)?,
    );

    let manifest = Manifest {
        schema: 1,
        id: args.id.to_string(),
        index,
        created_at: now(),
        source: Source {
            kind: "repo".to_string(),
            repo: Some(repo),
            base: Some(base),
            base_rev: Some(args.base.to_string()),
        },
        tool: ToolInfo {
            version: TOOL_VERSION.to_string(),
            rsdd_commit: freeze.rsdd_commit.clone(),
        },
        variant_order: order_for(index),
        actual_order: Vec::new(),
        runs: BTreeMap::new(),
        files,
        llm: BTreeMap::new(),
        blind: None,
        marking: None,
        report: None,
        import: None,
        cleaned: None,
    };
    manifest.save(layout)?;
    Ok(manifest)
}

pub fn next_index(layout: &Layout) -> Result<u32> {
    let tasks = layout.root.join("tasks");
    let mut highest = 0;
    if tasks.is_dir() {
        for entry in fs::read_dir(&tasks)? {
            let path = entry?.path().join(MANIFEST);
            if path.is_file() {
                let manifest: Manifest = read_json(&path)?;
                highest = highest.max(manifest.index);
            }
        }
    }
    Ok(highest + 1)
}

impl Manifest {
    pub fn load(layout: &Layout, id: &str) -> Result<Manifest> {
        validate_id(id, "task id")?;
        let path = layout.task_dir(id).join(MANIFEST);
        if !path.is_file() {
            bail!("task {id} does not exist; run `rsdd-eval init {id} ...` first");
        }
        read_json(&path)
    }

    pub fn save(&self, layout: &Layout) -> Result<()> {
        write_json(&layout.task_dir(&self.id).join(MANIFEST), self)
    }

    pub fn verify_files(&self, layout: &Layout, names: &[&str]) -> Result<()> {
        let dir = layout.task_dir(&self.id);
        for name in names {
            let recorded = self
                .files
                .get(*name)
                .with_context(|| format!("no hash recorded for {name}"))?;
            if &sha256_file(&dir.join(name))? != recorded {
                bail!("{name} changed since it was recorded; raw files must not be edited");
            }
        }
        Ok(())
    }

    pub fn current_run(&self, variant: &str) -> Option<&RunRecord> {
        self.runs.get(variant).and_then(VariantRuns::current)
    }

    pub fn is_collected(&self, layout: &Layout, variant: &str) -> bool {
        self.current_run(variant).is_some_and(|record| {
            record.state == RunState::Done
                && layout
                    .task_dir(&self.id)
                    .join(&record.dir)
                    .join(QUESTIONS)
                    .is_file()
        })
    }

    // A failed or interrupted variant stays next until a retry finishes, so
    // the recorded order is kept.
    pub fn next_variant(&self) -> Option<&str> {
        self.variant_order
            .iter()
            .find(|v| self.current_run(v).map(|r| r.state) != Some(RunState::Done))
            .map(String::as_str)
    }
}

pub fn status(layout: &Layout, manifest: &Manifest) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "task {} (index {})\n",
        manifest.id, manifest.index
    ));
    out.push_str(&format!(
        "base {} in {}\n",
        manifest.source.base_text(),
        manifest.source.repo.as_deref().map_or_else(
            || "no recorded repository".to_string(),
            |r| r.display().to_string()
        )
    ));
    out.push_str(&format!("order {}\n", manifest.variant_order.join(" ")));
    for variant in &manifest.variant_order {
        let state = match manifest.current_run(variant) {
            None => "not run".to_string(),
            Some(record) => {
                let mut text =
                    format!("{} (position {})", record.state.describe(), record.position);
                if record.out_of_order {
                    text.push_str(", out of order");
                }
                if record.attempt > 1 {
                    text.push_str(&format!(", attempt {}", record.attempt));
                }
                if manifest.is_collected(layout, variant) {
                    text.push_str(", collected");
                }
                text
            }
        };
        out.push_str(&format!("  {variant}: {state}\n"));
    }
    out.push_str(&next_step(layout, manifest));
    out
}

fn next_step(layout: &Layout, manifest: &Manifest) -> String {
    if let Some(variant) = manifest.next_variant() {
        let flags = match manifest.current_run(variant).map(|r| r.state) {
            None => "",
            Some(RunState::NeedsHuman) => " --continue (or --abort)",
            Some(_) => " --retry",
        };
        return format!("next: rsdd-eval run {} {variant}{flags}\n", manifest.id);
    }
    let pending: Vec<&String> = manifest
        .variant_order
        .iter()
        .filter(|v| !manifest.is_collected(layout, v))
        .collect();
    match pending.first() {
        Some(variant) => format!("next: rsdd-eval collect {} {variant}\n", manifest.id),
        None => blind_step(layout, manifest),
    }
}

fn blind_step(layout: &Layout, manifest: &Manifest) -> String {
    let id = &manifest.id;
    let Some(published) = &manifest.blind else {
        if !blind::normalized_exists(layout, manifest) {
            return format!("next: rsdd-eval blind normalize {id}\n");
        }
        if !blind::proposal_exists(layout, manifest) {
            return format!("next: rsdd-eval blind group {id}\n");
        }
        return format!(
            "next: copy {} to {} and correct the groups, then rsdd-eval blind publish {id} (or publish the proposal unreviewed with --accept-proposal)\n",
            blind::PROPOSED,
            blind::GROUPS
        );
    };
    let mut out = format!("blind: {} questions published\n", published.questions);
    if let Some(lock) = manifest.marking.as_ref().and_then(|m| m.lock.as_ref()) {
        out.push_str(&format!("marks: locked at {}\n", lock.locked_at));
        out.push_str(&scoring_step(layout, manifest));
        return out;
    }
    let (marked, total) = mark::progress(layout, manifest).unwrap_or((0, published.questions));
    out.push_str(&format!("marks: {marked} of {total}\n"));
    if marked < total {
        out.push_str(&format!(
            "next: rsdd-eval mark {id} (or fill in {})\n",
            blind::MARKS
        ));
    } else {
        out.push_str(&format!("next: rsdd-eval mark {id} --lock\n"));
    }
    out
}

fn scoring_step(layout: &Layout, manifest: &Manifest) -> String {
    let id = &manifest.id;
    let dir = layout.task_dir(id);
    if let Some(report) = &manifest.report {
        let mut out = format!(
            "report: {} written at {} (matching from the {}, verdicts from the {})\n",
            score::REPORT,
            report.generated_at,
            report.matching_from,
            report.silent_from
        );
        match &manifest.cleaned {
            Some(clean) => out.push_str(&format!(
                "cleaned at {}\nnext: rsdd-eval aggregate\n",
                clean.cleaned_at
            )),
            None => out.push_str(&format!(
                "next: rsdd-eval aggregate; rsdd-eval clean {id} removes the worktrees\n"
            )),
        }
        return out;
    }
    if !dir.join(score::MATCHING_PROPOSED).is_file() {
        return format!("next: rsdd-eval match {id}\n");
    }
    if !dir.join(score::SILENT_PROPOSED).is_file() {
        return format!(
            "next: copy {} to {} and correct it, then rsdd-eval silent {id} (or accept the proposal unreviewed with --accept-proposal)\n",
            score::MATCHING_PROPOSED,
            score::MATCHING
        );
    }
    format!(
        "next: copy {} to {} and correct it, then rsdd-eval report {id} (or use both proposals unreviewed with --accept-proposals)\n",
        score::SILENT_PROPOSED,
        score::SILENT
    )
}

fn make_writable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable(&entry.path());
            }
        }
    }
}

pub fn clean(layout: &Layout, id: &str) -> Result<CleanRecord> {
    let mut manifest = Manifest::load(layout, id)?;
    if manifest.report.is_none() {
        bail!(
            "task {id} has no report yet; clean refuses before `rsdd-eval report {id}`, because the silent-decision step reads the rsdd worktree"
        );
    }
    let mut removed = Vec::new();
    for variant in VARIANTS {
        let path = layout.worktree(id, variant);
        if !path.exists() {
            continue;
        }
        let repo = manifest.source.repo()?;
        let target = path.to_str().context("worktree path is not valid UTF-8")?;
        git(repo, &["worktree", "remove", "--force", target])?;
        removed.push(path.display().to_string());
    }
    if let Some(repo) = &manifest.source.repo
        && repo.is_dir()
    {
        git(repo, &["worktree", "prune"])?;
    }
    let worktrees = layout.worktrees_of(id);
    if worktrees.is_dir() {
        fs::remove_dir(&worktrees)
            .with_context(|| format!("cannot remove {}", worktrees.display()))?;
    }
    let staging = layout.staging_of(id);
    if staging.exists() {
        make_writable(&staging);
        fs::remove_dir_all(&staging)
            .with_context(|| format!("cannot remove {}", staging.display()))?;
        removed.push(staging.display().to_string());
    }
    let record = CleanRecord {
        cleaned_at: now(),
        removed,
    };
    manifest.cleaned = Some(record.clone());
    manifest.save(layout)?;
    Ok(record)
}
