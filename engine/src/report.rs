use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::analysis::{load_matching, rsdd_diff_path};
use crate::blind::{BLIND_META, BlindMeta, NOTES};
use crate::collect::QuestionsFile;
use crate::config::Layout;
use crate::reference::Item;
use crate::score::{
    DiffMap, EvidenceCheck, Locked, MATCHING, MATCHING_PROPOSED, MatchType, REPORT, RSDD_FILES,
    Reading, RsddFiles, SCORING, SILENT, SILENT_PROPOSED, SilentFile, THREATS, Verdict,
    check_evidence, covered, load_locked, not_on_list, share_percent, share_text,
    uncovered_by_rsdd,
};
use crate::task::{Manifest, QUESTIONS, TASK_TEXT, VARIANTS};
use crate::util::{TOOL_VERSION, now, read_json, sha256_bytes, sha256_file, write_json};
use crate::variant::{RUN_FILE, RunFile};

pub const SUMMARY_MD: &str = "summary.md";
pub const SUMMARY_JSON: &str = "summary.json";
pub const PLANNED_TASKS: usize = 5;
pub const PRECISION_THRESHOLD: f64 = 0.6;
pub const COVERAGE_TASKS_NEEDED: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportRecord {
    pub generated_at: String,
    pub matching_from: String,
    pub silent_from: String,
    pub scoring_sha256: String,
    pub report_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputFile {
    pub file: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindScore {
    pub number: usize,
    pub variants: Vec<String>,
    pub sources: Vec<String>,
    pub important: bool,
    pub decision: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantScore {
    pub variant: String,
    pub asked: usize,
    pub important: usize,
    pub share_percent: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Coverage {
    pub variant: String,
    pub strict_items: Vec<usize>,
    pub lenient_items: Vec<usize>,
    pub full_items: Vec<usize>,
    pub strict_not_on_list: usize,
    pub lenient_not_on_list: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchScore {
    pub item: usize,
    pub question: usize,
    pub variants: Vec<String>,
    #[serde(rename = "type")]
    pub kind: MatchType,
    pub reading: Reading,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckedEvidence {
    pub path: String,
    pub line: usize,
    pub check: EvidenceCheck,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SilentScore {
    pub item: usize,
    pub text: String,
    pub verdict: Verdict,
    pub explanation: String,
    pub evidence: Vec<CheckedEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scoring {
    pub schema: u32,
    pub task: String,
    pub index: u32,
    pub tool_version: String,
    pub source_kind: String,
    pub imported: bool,
    pub base_commit: Option<String>,
    pub models: Vec<String>,
    pub agents: Vec<String>,
    pub rater_kind: String,
    pub variant_order: Vec<String>,
    pub actual_order: Vec<String>,
    pub inputs: Vec<InputFile>,
    pub matching_from: String,
    pub silent_from: String,
    pub source_questions: usize,
    pub blind_parts: Vec<String>,
    pub blind_questions: Vec<BlindScore>,
    pub primary: Vec<VariantScore>,
    pub shared_important: Vec<usize>,
    pub reference_items: Vec<Item>,
    pub secondary: Vec<Coverage>,
    pub matches: Vec<MatchScore>,
    pub not_asked_by_any: Vec<usize>,
    pub silent: Vec<SilentScore>,
    pub rsdd_found_missed_by_grill: usize,
    pub threats: Vec<String>,
    pub raw_data: Vec<String>,
}

impl Scoring {
    pub fn primary_of(&self, variant: &str) -> Option<&VariantScore> {
        self.primary.iter().find(|p| p.variant == variant)
    }

    pub fn coverage_of(&self, variant: &str) -> Option<&Coverage> {
        self.secondary.iter().find(|c| c.variant == variant)
    }
}

pub struct ReportOptions<'a> {
    pub task: &'a str,
    pub accept_proposals: bool,
}

pub fn display_name(variant: &str) -> &str {
    match variant {
        "grill" => "grill-me",
        "control" => "control",
        "rsdd" => "RSDD",
        other => other,
    }
}

fn names(variants: &[String]) -> String {
    let names: Vec<&str> = variants.iter().map(|v| display_name(v)).collect();
    match names.as_slice() {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

const DECISION_LABELS: &[&str] = &["**Decision:**", "**Решение:**"];
const OPTIONS_LABELS: &[&str] = &["**Options:**", "**Варианты:**"];
const RISK_LABELS: &[&str] = &["**Risk:**", "**Риск:**"];

fn decision_of(body: &str) -> String {
    for line in body.lines() {
        if let Some(rest) = DECISION_LABELS
            .iter()
            .find_map(|label| line.trim().strip_prefix(label))
        {
            return rest.trim().to_string();
        }
    }
    body.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn blind_parts(locked: &Locked) -> Vec<String> {
    let mut parts = Vec::new();
    for (labels, name) in [
        (DECISION_LABELS, "Decision"),
        (OPTIONS_LABELS, "Options"),
        (RISK_LABELS, "Risk"),
    ] {
        if locked
            .questions
            .iter()
            .all(|q| labels.iter().any(|label| q.text.contains(label)))
        {
            parts.push(name.to_string());
        }
    }
    parts
}

fn load_silent(
    layout: &Layout,
    manifest: &Manifest,
    accept: bool,
) -> Result<(SilentFile, &'static str, String)> {
    let dir = layout.task_dir(&manifest.id);
    let (path, from, name) = match (dir.join(SILENT).is_file(), accept) {
        (true, _) => (dir.join(SILENT), "human", SILENT),
        (false, true) => {
            if !dir.join(SILENT_PROPOSED).is_file() {
                bail!(
                    "{SILENT_PROPOSED} does not exist; run `rsdd-eval silent {}` first",
                    manifest.id
                );
            }
            (dir.join(SILENT_PROPOSED), "proposal", SILENT_PROPOSED)
        }
        (false, false) => bail!(
            "{SILENT} does not exist; copy {SILENT_PROPOSED} to {SILENT} and correct it, or pass --accept-proposals to use the proposals unreviewed"
        ),
    };
    let file: SilentFile = read_json(&path)?;
    if file.task != manifest.id {
        bail!("{name} belongs to task {}, not {}", file.task, manifest.id);
    }
    Ok((file, from, sha256_file(&path)?))
}

type VariantRun = (String, Option<RunFile>, Option<QuestionsFile>);

fn current_runs(layout: &Layout, manifest: &Manifest) -> Result<Vec<VariantRun>> {
    let mut runs = Vec::new();
    for variant in VARIANTS {
        let Some(record) = manifest.current_run(variant) else {
            bail!("variant {variant} of task {} has no run", manifest.id);
        };
        let dir = layout.task_dir(&manifest.id).join(&record.dir);
        let run = dir.join(RUN_FILE);
        let questions = dir.join(QUESTIONS);
        runs.push((
            variant.to_string(),
            run.is_file().then(|| read_json(&run)).transpose()?,
            questions
                .is_file()
                .then(|| read_json(&questions))
                .transpose()?,
        ));
    }
    Ok(runs)
}

fn raw_data(layout: &Layout, manifest: &Manifest) -> Result<Vec<String>> {
    let dir = layout.task_dir(&manifest.id);
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files)?;
    let mut llm: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut out = Vec::new();
    for file in files {
        if let Some(rest) = file.strip_prefix("llm/") {
            let mut parts = rest.splitn(3, '/');
            if let (Some(step), Some(attempt)) = (parts.next(), parts.next()) {
                llm.entry(step.to_string())
                    .or_default()
                    .insert(attempt.to_string());
            }
            continue;
        }
        if file == crate::task::MANIFEST
            || file == SCORING
            || file == REPORT
            || file.ends_with(".tmp")
        {
            continue;
        }
        out.push(format!("`{file}`"));
    }
    for (step, attempts) in llm {
        out.push(format!(
            "`llm/{step}/` ({} attempt{})",
            attempts.len(),
            if attempts.len() == 1 { "" } else { "s" }
        ));
    }
    out.push(format!("`{SCORING}`"));
    out.push(format!("`{REPORT}`"));
    Ok(out)
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .collect::<std::result::Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk(base, &path, out)?;
        } else {
            let rel = path.strip_prefix(base)?.to_string_lossy().to_string();
            out.push(rel);
        }
    }
    Ok(())
}

struct Facts {
    imported: bool,
    models: Vec<String>,
    agents: Vec<String>,
    rater_kind: String,
}

#[allow(clippy::too_many_arguments)]
fn threats(
    layout: &Layout,
    manifest: &Manifest,
    facts: &Facts,
    runs: &[VariantRun],
    parts: &[String],
    matching_from: &str,
    silent_from: &str,
    silent: &SilentFile,
    checks: &[SilentScore],
) -> Result<Vec<String>> {
    let dir = layout.task_dir(&manifest.id);
    let mut out = Vec::new();
    let model = match facts.models.as_slice() {
        [] => "a model that was not recorded".to_string(),
        [one] => format!("one model (`{one}`)"),
        many => format!("{} models ({})", many.len(), many.join(", ")),
    };
    out.push(format!(
        "One task, one codebase, {model}, one rater (kind `{}`), who answers and marks the questions of every variant.",
        facts.rater_kind
    ));
    out.push(
        "The ground truth is pooled from the questions asked: an important decision that no variant raised is invisible to the primary measure."
            .to_string(),
    );
    if facts.imported {
        out.push("This task was run by hand and imported. Metadata that the hand run did not record (session ids, timestamps, agent CLI version and any other missing field) is stored as null.".to_string());
    }
    let rewrite = if dir.join(NOTES).is_file() {
        format!(
            "The question rewrite was done by an agent. Merges and wording choices are recorded in `{NOTES}`."
        )
    } else if dir.join("sealed/import/notes.md").is_file() {
        "The question rewrite was done by an agent. Merges and wording choices are recorded in `sealed/import/notes.md`.".to_string()
    } else {
        "The question rewrite was done by an agent; no record of its merges and wording choices was found.".to_string()
    };
    out.push(rewrite);
    if parts != ["Decision", "Options", "Risk"] {
        let shown = if parts.is_empty() {
            "no common labelled parts".to_string()
        } else {
            parts.join(" and ")
        };
        out.push(format!(
            "The blind questions showed {shown}, not the Decision, Options and Risk of tasks blinded by the engine, so the rater saw a different format."
        ));
    } else {
        out.push("The blind format (Decision, Options, Risk) differs from the Decision and Options of the evaluation protocol. Where an original question stated no risk, the Risk line was written by the normaliser.".to_string());
    }
    if !facts.imported {
        out.push("The grill-me transcript was split into single questions by an LLM step (`extract-grill`) that the human did not review, so grill-me's asked count depends on that split.".to_string());
    }
    out.push("grill-me questions were answered interactively, while control and RSDD questions were collected without answers. grill-me's later questions depend on earlier answers.".to_string());
    if dir.join(BLIND_META).is_file() {
        let meta: BlindMeta = read_json(&dir.join(BLIND_META))?;
        if meta.groups_from == "human" {
            out.push("The human corrected the duplicate groups before marking and so saw the grouped question texts.".to_string());
        } else {
            out.push(
                "The duplicate merges were proposed by the normaliser and accepted unreviewed."
                    .to_string(),
            );
        }
    }
    if manifest.actual_order != manifest.variant_order {
        out.push(format!(
            "The variants ran in the order {}, not in the planned order {}.",
            manifest.actual_order.join(", "),
            manifest.variant_order.join(", ")
        ));
    }
    for (variant, record) in &manifest.runs {
        if record.attempts.len() > 1 {
            out.push(format!(
                "Variant {} needed {} attempts; the earlier attempts failed or were interrupted.",
                display_name(variant),
                record.attempts.len()
            ));
        }
        if record.attempts.iter().any(|a| a.out_of_order) {
            out.push(format!(
                "Variant {} was run out of the recorded order (`--out-of-order`).",
                display_name(variant)
            ));
        }
    }
    for (variant, run, _) in runs {
        let Some(run) = run else { continue };
        for violation in &run.violations {
            out.push(format!(
                "Rule violation in the {} run: {violation}.",
                display_name(variant)
            ));
        }
        for action in &run.human {
            out.push(format!(
                "The {} run waited for the human (`{}`), who chose `{}`.",
                display_name(variant),
                action.about,
                action.action
            ));
        }
    }
    if let Some(marking) = &manifest.marking
        && (marking.no_wait || marking.lock.as_ref().is_some_and(|l| l.no_wait))
    {
        out.push(
            "Marking started less than 24 hours after the last recorded answer (`--no-wait`)."
                .to_string(),
        );
    }
    if matching_from == "proposal" {
        out.push(
            "The reference-list matching is the LLM proposal, accepted without human correction."
                .to_string(),
        );
    }
    if silent_from == "proposal" {
        out.push(
            "The silent-decision verdicts are the LLM proposal, accepted without human correction."
                .to_string(),
        );
    }
    for violation in &silent.violations {
        out.push(format!("Silent-decision analysis: {violation}."));
    }
    if checks.iter().any(|s| {
        s.evidence
            .iter()
            .any(|e| e.check == EvidenceCheck::NotChecked)
    }) {
        out.push("Some silent-decision evidence could not be checked against the rsdd worktree, because no snapshot of it was taken.".to_string());
    }
    if facts.imported {
        out.push(
            "The time at which the RSDD diff was captured is not recorded for an imported task."
                .to_string(),
        );
    }
    if facts.agents.len() > 1 {
        out.push(format!(
            "The variants ran on different agent CLIs: {}.",
            facts.agents.join(", ")
        ));
    }
    let extra = dir.join(THREATS);
    if extra.is_file() {
        for line in fs::read_to_string(&extra)?.lines() {
            let trimmed = line.trim();
            let text = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
                .unwrap_or(trimmed);
            if !text.is_empty() && !text.starts_with('#') {
                out.push(text.to_string());
            }
        }
    }
    Ok(out)
}

pub fn score(layout: &Layout, opts: ReportOptions) -> Result<(Scoring, String)> {
    let mut manifest = Manifest::load(layout, opts.task)?;
    let locked = load_locked(layout, &manifest)?;
    let names: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
    manifest.verify_files(layout, &names)?;
    let dir = layout.task_dir(&manifest.id);
    let (matching, matching_from, matching_sha) =
        load_matching(layout, &manifest, &locked, opts.accept_proposals)?;
    let (silent, silent_from, silent_sha) = load_silent(layout, &manifest, opts.accept_proposals)?;

    let uncovered = uncovered_by_rsdd(&locked, &matching.matches);
    let expected: Vec<usize> = uncovered.iter().map(|i| i.item).collect();
    let mut found: Vec<usize> = silent.items.iter().map(|i| i.item).collect();
    found.sort();
    if found != expected {
        bail!(
            "the silent-decision file covers items {:?}, but under the matching used RSDD did not cover items {:?}; run `rsdd-eval silent {}` again (or correct {SILENT})",
            found,
            expected,
            manifest.id
        );
    }
    for item in &silent.items {
        if item.verdict.needs_evidence() && item.evidence.is_empty() {
            bail!(
                "item {} is `{:?}` but cites no evidence",
                item.item,
                item.verdict
            );
        }
    }

    let diff_rel = rsdd_diff_path(&manifest)?;
    let diff_bytes =
        fs::read(dir.join(&diff_rel)).with_context(|| format!("cannot read {diff_rel}"))?;
    let diff = DiffMap::parse(&String::from_utf8_lossy(&diff_bytes));
    let snapshot: Option<RsddFiles> = if dir.join(RSDD_FILES).is_file() {
        let snapshot: RsddFiles = read_json(&dir.join(RSDD_FILES))?;
        (snapshot.diff_sha256 == sha256_bytes(&diff_bytes)).then_some(snapshot)
    } else {
        None
    };
    let silent_scores: Vec<SilentScore> = silent
        .items
        .iter()
        .map(|item| SilentScore {
            item: item.item,
            text: item.text.clone(),
            verdict: item.verdict,
            explanation: item.explanation.clone(),
            evidence: item
                .evidence
                .iter()
                .map(|e| CheckedEvidence {
                    path: e.path.clone(),
                    line: e.line,
                    check: check_evidence(&diff, snapshot.as_ref(), e),
                })
                .collect(),
        })
        .collect();

    let runs = current_runs(layout, &manifest)?;
    let mut models = BTreeSet::new();
    let mut agents = BTreeSet::new();
    for (_, _, questions) in &runs {
        if let Some(q) = questions {
            if let Some(model) = &q.model {
                models.insert(model.clone());
            }
            if let Some(agent) = &q.agent {
                let version = q.agent_version.as_deref().unwrap_or("version not recorded");
                agents.insert(format!("{agent} {version}"));
            }
        }
    }
    let imported = manifest.import.is_some();
    if let Some(import) = &manifest.import {
        models.extend(import.model.clone());
        if agents.is_empty()
            && let Some(agent) = &import.agent
        {
            agents.insert(format!("{agent} version not recorded"));
        }
    }
    let rater_kind = manifest
        .marking
        .as_ref()
        .and_then(|m| m.lock.as_ref())
        .map(|l| l.rater_kind.clone())
        .unwrap_or_default();
    let facts = Facts {
        imported,
        models: models.into_iter().collect(),
        agents: agents.into_iter().collect(),
        rater_kind,
    };

    let blind_questions: Vec<BlindScore> = locked
        .questions
        .iter()
        .map(|q| BlindScore {
            number: q.number,
            variants: locked.variants[&q.number].clone(),
            sources: locked
                .key
                .questions
                .iter()
                .find(|k| k.number == q.number)
                .map(|k| k.sources.clone())
                .unwrap_or_default(),
            important: locked.important[&q.number],
            decision: decision_of(&q.text),
        })
        .collect();
    let primary: Vec<VariantScore> = VARIANTS
        .iter()
        .map(|v| {
            let asked = locked.asked_by(v);
            let important = asked.iter().filter(|n| locked.important[n]).count();
            VariantScore {
                variant: v.to_string(),
                asked: asked.len(),
                important,
                share_percent: share_percent(important, asked.len()),
            }
        })
        .collect();
    let shared_important: Vec<usize> = blind_questions
        .iter()
        .filter(|q| q.important && q.variants.len() > 1)
        .map(|q| q.number)
        .collect();
    let secondary: Vec<Coverage> = VARIANTS
        .iter()
        .map(|v| {
            let asked = locked.asked_by(v);
            let full: BTreeSet<usize> = matching
                .matches
                .iter()
                .filter(|m| {
                    asked.contains(&m.question)
                        && m.reading == Reading::Strict
                        && m.kind == MatchType::Full
                })
                .map(|m| m.item)
                .collect();
            Coverage {
                variant: v.to_string(),
                strict_items: covered(&locked, &matching.matches, v, false)
                    .into_iter()
                    .collect(),
                lenient_items: covered(&locked, &matching.matches, v, true)
                    .into_iter()
                    .collect(),
                full_items: full.into_iter().collect(),
                strict_not_on_list: not_on_list(&locked, &matching.matches, v, false),
                lenient_not_on_list: not_on_list(&locked, &matching.matches, v, true),
            }
        })
        .collect();
    let matches: Vec<MatchScore> = matching
        .matches
        .iter()
        .map(|m| MatchScore {
            item: m.item,
            question: m.question,
            variants: locked.variants[&m.question].clone(),
            kind: m.kind,
            reading: m.reading,
            reason: m.reason.clone(),
        })
        .collect();
    let any_strict: BTreeSet<usize> = matching
        .matches
        .iter()
        .filter(|m| m.reading == Reading::Strict)
        .map(|m| m.item)
        .collect();
    let not_asked_by_any: Vec<usize> = locked
        .items
        .iter()
        .map(|i| i.item)
        .filter(|i| !any_strict.contains(i))
        .collect();
    let grill = locked.asked_by("grill");
    let rsdd_found_missed_by_grill = locked
        .asked_by("rsdd")
        .into_iter()
        .filter(|n| locked.important[n] && !grill.contains(n))
        .count();
    let parts = blind_parts(&locked);
    let threats = threats(
        layout,
        &manifest,
        &facts,
        &runs,
        &parts,
        matching_from,
        silent_from,
        &silent,
        &silent_scores,
    )?;

    let mut inputs = Vec::new();
    for name in [
        crate::task::REFERENCE,
        crate::blind::BLIND,
        crate::blind::KEY,
        crate::blind::MARKS,
        diff_rel.as_str(),
    ] {
        inputs.push(InputFile {
            file: name.to_string(),
            sha256: manifest.files[name].clone(),
        });
    }
    inputs.push(InputFile {
        file: if matching_from == "human" {
            MATCHING
        } else {
            MATCHING_PROPOSED
        }
        .to_string(),
        sha256: matching_sha,
    });
    inputs.push(InputFile {
        file: if silent_from == "human" {
            SILENT
        } else {
            SILENT_PROPOSED
        }
        .to_string(),
        sha256: silent_sha,
    });
    if let Some(snapshot) = manifest.files.get(RSDD_FILES) {
        inputs.push(InputFile {
            file: RSDD_FILES.to_string(),
            sha256: snapshot.clone(),
        });
    }

    let scoring = Scoring {
        schema: 1,
        task: manifest.id.clone(),
        index: manifest.index,
        tool_version: TOOL_VERSION.to_string(),
        source_kind: manifest.source.kind.clone(),
        imported,
        base_commit: manifest.source.base.clone(),
        models: facts.models.clone(),
        agents: facts.agents.clone(),
        rater_kind: facts.rater_kind.clone(),
        variant_order: manifest.variant_order.clone(),
        actual_order: manifest.actual_order.clone(),
        inputs,
        matching_from: matching_from.to_string(),
        silent_from: silent_from.to_string(),
        source_questions: locked.source_count(),
        blind_parts: parts,
        blind_questions,
        primary,
        shared_important,
        reference_items: locked.items.clone(),
        secondary,
        matches,
        not_asked_by_any,
        silent: silent_scores,
        rsdd_found_missed_by_grill,
        threats,
        raw_data: raw_data(layout, &manifest)?,
    };
    let task_text = fs::read_to_string(dir.join(TASK_TEXT))?;
    let report = render_report(&scoring, &manifest, &task_text);
    fs::create_dir_all(dir.join("scoring"))?;
    write_json(&dir.join(SCORING), &scoring)?;
    fs::write(dir.join(REPORT), &report).with_context(|| format!("cannot write {REPORT}"))?;
    manifest.report = Some(ReportRecord {
        generated_at: now(),
        matching_from: matching_from.to_string(),
        silent_from: silent_from.to_string(),
        scoring_sha256: sha256_file(&dir.join(SCORING))?,
        report_sha256: sha256_bytes(report.as_bytes()),
    });
    manifest.save(layout)?;
    Ok((scoring, report))
}

fn one_line(text: &str) -> String {
    let paragraph = text
        .split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty() && !p.starts_with('#'))
        .unwrap_or_default();
    paragraph.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

fn item_list(items: &[usize]) -> String {
    if items.is_empty() {
        return "none".to_string();
    }
    items
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn render_report(s: &Scoring, manifest: &Manifest, task_text: &str) -> String {
    let mut out = String::new();
    let total_items = s.reference_items.len();
    out.push_str(&format!("# Evaluation, task {}: {}\n\n", s.index, s.task));
    out.push_str(&format!(
        "Status: task {} of {PLANNED_TASKS} planned tasks. A single task is a signal, not a result.\n\n",
        s.index
    ));

    out.push_str("## Setup\n\n| | |\n| --- | --- |\n");
    out.push_str(&format!("| Task | \"{}\" |\n", cell(&one_line(task_text))));
    let codebase = manifest
        .source
        .repo
        .as_deref()
        .and_then(|r| r.file_name())
        .map_or_else(
            || "not recorded".to_string(),
            |n| format!("`{}`", n.to_string_lossy()),
        );
    out.push_str(&format!("| Codebase | {codebase} |\n"));
    let base = s.base_commit.as_deref().map_or_else(
        || "not recorded".to_string(),
        |b| format!("`{}` for all three variants", &b[..b.len().min(7)]),
    );
    out.push_str(&format!("| Base commit | {base} |\n"));
    let model = match s.models.as_slice() {
        [] => "not recorded".to_string(),
        [one] => format!("`{one}`, a fresh session per variant"),
        many => many
            .iter()
            .map(|m| format!("`{m}`"))
            .collect::<Vec<_>>()
            .join(", "),
    };
    out.push_str(&format!("| Model | {model} |\n"));
    let agents = if s.agents.is_empty() {
        "not recorded".to_string()
    } else {
        s.agents.join(", ")
    };
    out.push_str(&format!("| Agent CLI | {agents} |\n"));
    out.push_str(&format!(
        "| Rater | kind `{}`, blind to the source of each question |\n",
        s.rater_kind
    ));
    let written = if s.imported {
        "imported with the hand-run task"
    } else {
        "recorded at `init`, before any variant ran"
    };
    out.push_str(&format!(
        "| Reference list | {total_items} decision{} {written} |\n",
        if total_items == 1 { "" } else { "s" }
    ));
    let order: Vec<&str> = s.actual_order.iter().map(|v| display_name(v)).collect();
    let planned: Vec<&str> = s.variant_order.iter().map(|v| display_name(v)).collect();
    let order_text = if s.actual_order == s.variant_order {
        format!("{} (the planned order)", order.join(", "))
    } else {
        format!("{} (planned: {})", order.join(", "), planned.join(", "))
    };
    out.push_str(&format!("| Variant order | {order_text} |\n\n"));

    out.push_str("Variants:\n\n");
    out.push_str("- **grill-me**: questions before code, no question limit.\n");
    out.push_str(
        "- **control**: questions before code, RSDD importance rules, at most 5 questions.\n",
    );
    out.push_str(
        "- **RSDD**: code first, then a reviewer in a clean context asks at most 5 questions.\n\n",
    );
    let format_text = if s.blind_parts.is_empty() {
        "one neutral format".to_string()
    } else {
        format!(
            "one neutral format ({}, no code references)",
            s.blind_parts
                .iter()
                .map(|p| p.to_lowercase())
                .collect::<Vec<_>>()
                .join(" + ")
        )
    };
    out.push_str(&format!(
        "Procedure: each variant's questions were collected, rewritten into {format_text}, deduplicated, shuffled and marked important or not important by the rater. {} source questions became {} blind questions.\n\n",
        s.source_questions,
        s.blind_questions.len()
    ));

    out.push_str("## Results\n\n### Primary: questions the rater marked important\n\n");
    out.push_str("This measure depends only on the rater's blind marks.\n\n");
    out.push_str(
        "| Variant | Asked | Important | Share important |\n| --- | ---: | ---: | ---: |\n",
    );
    for p in &s.primary {
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            display_name(&p.variant),
            p.asked,
            p.important,
            share_text(p.share_percent)
        ));
    }
    out.push('\n');
    if s.shared_important.is_empty() {
        out.push_str("No important question was asked by more than one variant.\n\n");
    } else {
        for number in &s.shared_important {
            let q = &s.blind_questions[number - 1];
            let both = if q.variants.len() == 2 {
                "both"
            } else {
                "each"
            };
            out.push_str(&format!(
                "Important blind question {number} ({}) was asked by {} and counts for {both}.\n",
                q.decision.trim_end_matches('.'),
                names(&q.variants)
            ));
        }
        out.push('\n');
    }

    out.push_str("### Secondary: coverage of the reference list\n\n");
    out.push_str(&format!(
        "This measure depends on matching the reference list's wording to the agents' wording, which is a judgment call. Matching: {}.\n\n",
        if s.matching_from == "human" {
            format!("the human's corrected `{MATCHING}`")
        } else {
            format!("the unreviewed proposal `{MATCHING_PROPOSED}`")
        }
    ));
    out.push_str(&format!(
        "| Variant | Items covered (of {total_items}) | Important questions not on the list |\n| --- | ---: | ---: |\n"
    ));
    for c in &s.secondary {
        out.push_str(&format!(
            "| {} | {} | {} |\n",
            display_name(&c.variant),
            c.strict_items.len(),
            c.strict_not_on_list
        ));
    }
    out.push('\n');
    let strict: Vec<&MatchScore> = s
        .matches
        .iter()
        .filter(|m| m.reading == Reading::Strict)
        .collect();
    let full = strict.iter().filter(|m| m.kind == MatchType::Full).count();
    if strict.is_empty() {
        out.push_str("No question matched a reference item under the strict reading.\n\n");
    } else if full == 0 {
        out.push_str("All strict matches were partial. No variant fully covered any item.\n\n");
    } else {
        out.push_str(&format!(
            "{full} strict match{} full and {} partial. Items fully covered: {}.\n\n",
            if full == 1 { " was" } else { "es were" },
            strict.len() - full,
            s.secondary
                .iter()
                .map(|c| format!("{} {}", display_name(&c.variant), item_list(&c.full_items)))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    out.push_str("Reference items:\n\n");
    for item in &s.reference_items {
        out.push_str(&format!("{}. {}\n", item.item, item.text));
    }
    out.push('\n');
    if s.matches.is_empty() {
        out.push_str("Matches: none.\n\n");
    } else {
        out.push_str("Matches:\n\n| Item | Blind question | Asked by | Type | Reading | Reason |\n| ---: | ---: | --- | --- | --- | --- |\n");
        for m in &s.matches {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                m.item,
                m.question,
                names(&m.variants),
                match m.kind {
                    MatchType::Full => "full",
                    MatchType::Partial => "partial",
                },
                match m.reading {
                    Reading::Strict => "strict",
                    Reading::Lenient => "lenient",
                },
                cell(&m.reason)
            ));
        }
        out.push('\n');
    }
    out.push_str(&sensitivity(s));

    out.push_str("## What RSDD missed, with evidence from its code\n\n");
    let none = s.not_asked_by_any.len();
    out.push_str(&format!(
        "{} of the {total_items} reference items {} not asked about by any variant under the strict reading ({}).",
        none,
        if none == 1 { "was" } else { "were" },
        if none == 0 {
            "none".to_string()
        } else {
            format!("items {}", item_list(&s.not_asked_by_any))
        }
    ));
    if s.silent.is_empty() {
        out.push_str(" RSDD's questions covered every reference item under the strict reading, so there is nothing to check in its code.\n\n");
    } else {
        out.push_str(&format!(
            " RSDD did not cover {} item{}; for each, the question is whether its code decided it silently. Verdicts: {}.\n\n",
            s.silent.len(),
            if s.silent.len() == 1 { "" } else { "s" },
            if s.silent_from == "human" {
                format!("the human's corrected `{SILENT}`")
            } else {
                format!("the unreviewed proposal `{SILENT_PROPOSED}`")
            }
        ));
        for item in &s.silent {
            let text = item.text.trim().trim_end_matches('.');
            let stop = if text.ends_with(['?', '!']) { "" } else { "." };
            let mut line = format!(
                "- **Item {}, {text}{stop}** {} {}",
                item.item,
                item.verdict.sentence(),
                item.explanation.trim()
            );
            if !item.evidence.is_empty() {
                let cites: Vec<String> = item
                    .evidence
                    .iter()
                    .map(|e| {
                        let flag = if e.check.is_problem() {
                            "check failed: "
                        } else {
                            ""
                        };
                        format!("`{}:{}` ({flag}{})", e.path, e.line, e.check.describe())
                    })
                    .collect();
                if !line.ends_with('.') {
                    line.push('.');
                }
                line.push_str(&format!(" Evidence: {}.", cites.join(", ")));
            }
            line.push_str(" The reviewer did not ask.\n");
            out.push_str(&line);
        }
        let silent = s
            .silent
            .iter()
            .filter(|i| i.verdict != Verdict::NotDecided)
            .count();
        out.push_str(&format!(
            "\nRSDD's code decided {silent} of these {} item{} at least partly without asking.\n\n",
            s.silent.len(),
            if s.silent.len() == 1 { "" } else { "s" }
        ));
    }

    out.push_str("## Threats to validity\n\n");
    for threat in &s.threats {
        out.push_str(&format!("- {threat}\n"));
    }
    out.push_str("\n## Raw data\n\n");
    out.push_str(&s.raw_data.join(", "));
    out.push_str(".\n");
    out
}

fn sensitivity(s: &Scoring) -> String {
    let mut changes = Vec::new();
    for c in &s.secondary {
        let name = display_name(&c.variant);
        if c.lenient_items.len() != c.strict_items.len() {
            changes.push(format!(
                "{name}'s coverage changes from {} to {}",
                c.strict_items.len(),
                c.lenient_items.len()
            ));
        }
        if c.lenient_not_on_list != c.strict_not_on_list {
            changes.push(format!(
                "{name}'s \"not on the list\" count drops from {} to {}",
                c.strict_not_on_list, c.lenient_not_on_list
            ));
        }
    }
    let lenient = s
        .matches
        .iter()
        .filter(|m| m.reading == Reading::Lenient)
        .count();
    if changes.is_empty() {
        return format!(
            "**Sensitivity.** The lenient reading ({lenient} lenient match{}) changes no coverage number. The primary measure does not depend on matching.\n\n",
            if lenient == 1 { "" } else { "es" }
        );
    }
    let max = s
        .secondary
        .iter()
        .map(|c| c.lenient_items.len() - c.strict_items.len())
        .max()
        .unwrap_or(0);
    format!(
        "**Sensitivity.** Under the lenient reading, which adds {lenient} lenient match{}, {}. Coverage changes by up to {max} item{} per variant. The primary measure does not change. Coverage numbers should be read with this in mind.\n\n",
        if lenient == 1 { "" } else { "es" },
        changes.join("; "),
        if max == 1 { "" } else { "s" }
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryRow {
    pub variant: String,
    pub asked: usize,
    pub important: usize,
    pub share_percent: Option<u32>,
    pub items_covered: usize,
    pub items_covered_lenient: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryTask {
    pub task: String,
    pub index: u32,
    pub scoring_sha256: String,
    pub items: usize,
    pub rsdd_found_missed_by_grill: usize,
    pub rows: Vec<SummaryRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SummaryTotal {
    pub variant: String,
    pub asked: usize,
    pub important: usize,
    pub pooled_share_percent: Option<u32>,
    pub mean_share: Option<f64>,
    pub tasks_scored: usize,
    pub tasks_not_scored: usize,
    pub items_covered: usize,
    pub items_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Criterion {
    pub name: String,
    pub rule: String,
    pub value: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub schema: u32,
    pub tool_version: String,
    pub planned_tasks: usize,
    pub tasks: Vec<SummaryTask>,
    pub totals: Vec<SummaryTotal>,
    pub criteria: Vec<Criterion>,
}

/// Precision is judged on the mean over all planned tasks, so it stays "open"
/// until every one has a report, even if the current mean already passes or
/// fails the threshold (DECISIONS.md, decision 19).
fn precision_state(done: usize, mean_share: Option<f64>) -> String {
    match mean_share {
        _ if done < PLANNED_TASKS => "open".to_string(),
        None => "open".to_string(),
        Some(mean) if mean >= PRECISION_THRESHOLD => "met".to_string(),
        Some(_) => "not met".to_string(),
    }
}

pub fn aggregate(layout: &Layout, ids: &[String]) -> Result<Summary> {
    let mut chosen = Vec::new();
    if ids.is_empty() {
        let tasks = layout.root.join("tasks");
        if tasks.is_dir() {
            let mut entries: Vec<String> = fs::read_dir(&tasks)?
                .filter_map(|e| e.ok())
                .filter(|e| e.path().join(crate::task::MANIFEST).is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            entries.sort();
            for id in entries {
                let manifest = Manifest::load(layout, &id)?;
                if manifest.report.is_some() {
                    chosen.push(manifest);
                }
            }
        }
    } else {
        for id in ids {
            let manifest = Manifest::load(layout, id)?;
            if manifest.report.is_none() {
                bail!("task {id} has no report; run `rsdd-eval report {id}` first");
            }
            chosen.push(manifest);
        }
    }
    if chosen.is_empty() {
        bail!("no task has a report yet; run `rsdd-eval report <task-id>` first");
    }
    chosen.sort_by_key(|m| (m.index, m.id.clone()));
    let mut tasks = Vec::new();
    for manifest in &chosen {
        let path = layout.task_dir(&manifest.id).join(SCORING);
        let sha = sha256_file(&path)?;
        let record = manifest.report.as_ref().expect("report");
        if sha != record.scoring_sha256 {
            bail!(
                "{SCORING} of task {} changed since its report was written; run `rsdd-eval report {}` again",
                manifest.id,
                manifest.id
            );
        }
        let scoring: Scoring = read_json(&path)?;
        let rows = VARIANTS
            .iter()
            .map(|v| {
                let p = scoring.primary_of(v).expect("primary score");
                let c = scoring.coverage_of(v).expect("coverage");
                SummaryRow {
                    variant: v.to_string(),
                    asked: p.asked,
                    important: p.important,
                    share_percent: p.share_percent,
                    items_covered: c.strict_items.len(),
                    items_covered_lenient: c.lenient_items.len(),
                }
            })
            .collect();
        tasks.push(SummaryTask {
            task: manifest.id.clone(),
            index: scoring.index,
            scoring_sha256: sha,
            items: scoring.reference_items.len(),
            rsdd_found_missed_by_grill: scoring.rsdd_found_missed_by_grill,
            rows,
        });
    }
    let totals: Vec<SummaryTotal> = VARIANTS
        .iter()
        .map(|v| {
            let rows: Vec<(&SummaryRow, usize)> = tasks
                .iter()
                .map(|t| {
                    (
                        t.rows.iter().find(|r| r.variant == *v).expect("row"),
                        t.items,
                    )
                })
                .collect();
            let asked = rows.iter().map(|(r, _)| r.asked).sum();
            let important = rows.iter().map(|(r, _)| r.important).sum();
            let shares: Vec<f64> = rows
                .iter()
                .filter(|(r, _)| r.asked > 0)
                .map(|(r, _)| r.important as f64 / r.asked as f64)
                .collect();
            SummaryTotal {
                variant: v.to_string(),
                asked,
                important,
                pooled_share_percent: share_percent(important, asked),
                mean_share: (!shares.is_empty())
                    .then(|| shares.iter().sum::<f64>() / shares.len() as f64),
                tasks_scored: shares.len(),
                tasks_not_scored: rows.len() - shares.len(),
                items_covered: rows.iter().map(|(r, _)| r.items_covered).sum(),
                items_total: rows.iter().map(|(_, items)| items).sum(),
            }
        })
        .collect();
    let rsdd = totals.iter().find(|t| t.variant == "rsdd").expect("rsdd");
    let done = tasks.len();
    let precision_state = precision_state(done, rsdd.mean_share);
    let finds = tasks
        .iter()
        .filter(|t| t.rsdd_found_missed_by_grill > 0)
        .count();
    let remaining = PLANNED_TASKS.saturating_sub(done);
    let coverage_state = if finds >= COVERAGE_TASKS_NEEDED {
        "met"
    } else if finds + remaining < COVERAGE_TASKS_NEEDED {
        "not met"
    } else {
        "open"
    };
    let criteria = vec![
        Criterion {
            name: "Precision".to_string(),
            rule: format!("RSDD's mean important per question is at least {PRECISION_THRESHOLD}"),
            value: rsdd.mean_share.map_or_else(
                || "n/a".to_string(),
                |m| {
                    format!(
                        "{:.2} over {} task{}",
                        m,
                        rsdd.tasks_scored,
                        if rsdd.tasks_scored == 1 { "" } else { "s" }
                    )
                },
            ),
            state: precision_state,
        },
        Criterion {
            name: "Coverage over grill-me".to_string(),
            rule: format!(
                "on at least {COVERAGE_TASKS_NEEDED} of the {PLANNED_TASKS} tasks, RSDD finds at least one important decision that grill-me missed"
            ),
            value: format!("{finds} of {done} task{}", if done == 1 { "" } else { "s" }),
            state: coverage_state.to_string(),
        },
    ];
    let summary = Summary {
        schema: 1,
        tool_version: TOOL_VERSION.to_string(),
        planned_tasks: PLANNED_TASKS,
        tasks,
        totals,
        criteria,
    };
    write_json(&layout.root.join(SUMMARY_JSON), &summary)?;
    fs::write(layout.root.join(SUMMARY_MD), render_summary(&summary))
        .with_context(|| format!("cannot write {SUMMARY_MD}"))?;
    Ok(summary)
}

fn mean_text(mean: Option<f64>) -> String {
    mean.map_or_else(
        || "n/a".to_string(),
        |m| format!("{}%", (m * 100.0).round() as i64),
    )
}

pub fn render_summary(s: &Summary) -> String {
    let mut out = String::from("# Evaluation summary\n\n");
    out.push_str(&format!(
        "{} of {} planned tasks have a report. Counts are raw; shares are rounded to whole percents.\n\n",
        s.tasks.len(),
        s.planned_tasks
    ));
    out.push_str("## Per task\n\n| Task | Variant | Asked | Important | Share important | Items covered |\n| --- | --- | ---: | ---: | ---: | ---: |\n");
    for task in &s.tasks {
        for row in &task.rows {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} of {} |\n",
                task.index,
                display_name(&row.variant),
                row.asked,
                row.important,
                share_text(row.share_percent),
                row.items_covered,
                task.items
            ));
        }
    }
    out.push_str("\n## Totals\n\n| Variant | Asked | Important | Pooled share | Mean per-task share | Items covered |\n| --- | ---: | ---: | ---: | ---: | ---: |\n");
    for t in &s.totals {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} of {} |\n",
            display_name(&t.variant),
            t.asked,
            t.important,
            share_text(t.pooled_share_percent),
            mean_text(t.mean_share),
            t.items_covered,
            t.items_total
        ));
    }
    let unscored: Vec<String> = s
        .totals
        .iter()
        .filter(|t| t.tasks_not_scored > 0)
        .map(|t| {
            format!(
                "{} asked nothing in {}",
                display_name(&t.variant),
                t.tasks_not_scored
            )
        })
        .collect();
    out.push('\n');
    if !unscored.is_empty() {
        out.push_str(&format!(
            "Tasks where a variant asked nothing are left out of its mean per-task share: {}.\n\n",
            unscored.join("; ")
        ));
    }
    out.push_str("## Hypothesis criteria\n\nBoth must hold.\n\n");
    for (index, c) in s.criteria.iter().enumerate() {
        out.push_str(&format!(
            "{}. **{}**: {}. Value: {}. State: **{}**.\n",
            index + 1,
            c.name,
            c.rule,
            c.value,
            c.state
        ));
    }
    let r = s.totals.iter().find(|t| t.variant == "rsdd");
    let k = s.totals.iter().find(|t| t.variant == "control");
    if let (Some(r), Some(k)) = (r, k) {
        out.push_str(&format!(
            "\nRSDD against control: important questions {} vs {}, pooled share {} vs {}, mean per-task share {} vs {}.\n",
            r.important,
            k.important,
            share_text(r.pooled_share_percent),
            share_text(k.pooled_share_percent),
            mean_text(r.mean_share),
            mean_text(k.mean_share)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precision_stays_open_until_all_planned_tasks_have_a_report() {
        for done in 0..PLANNED_TASKS {
            assert_eq!(precision_state(done, Some(1.0)), "open");
            assert_eq!(precision_state(done, Some(0.0)), "open");
        }
        assert_eq!(
            precision_state(PLANNED_TASKS, Some(PRECISION_THRESHOLD)),
            "met"
        );
        assert_eq!(precision_state(PLANNED_TASKS, Some(0.59)), "not met");
        assert_eq!(precision_state(PLANNED_TASKS, None), "open");
    }
}
