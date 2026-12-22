use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use crate::collect::json_object;
use crate::config::{Config, Layout};
use crate::freeze;
use crate::llm::{self, LlmAttempt, LlmState, StepRequest};
use crate::reference::Item;
use crate::score::{
    DiffMap, Evidence, Locked, MATCHING, MATCHING_PROPOSED, Match, MatchType, MatchingFile,
    RSDD_FILES, Reading, RsddFiles, SILENT_PROPOSED, SilentFile, SilentItem, Verdict, load_locked,
    uncovered_by_rsdd, validate_matches,
};
use crate::task::{Manifest, TASK_TEXT};
use crate::util::{read_json, sha256_bytes, sha256_file, write_json, write_raw};
use crate::variant::{brief_body, open_agent, path_text, render, rsdd};
use crate::worktree;

pub const MATCH_STEP: &str = "match";
pub const MATCH_PROMPT: &str = "eval/prompts/match.md";
pub const SILENT_STEP: &str = "silent";
pub const SILENT_PROMPT: &str = "eval/prompts/silent.md";

const TASK_INPUT: &str = "task.md";
const ITEMS_INPUT: &str = "items.json";
const QUESTIONS_INPUT: &str = "questions.json";
const DIFF_INPUT: &str = "diff.patch";
const NO_WORKTREE: &str = "not available; use the diff only";

pub struct StepOptions<'a> {
    pub task: &'a str,
    pub agent: Option<&'a str>,
    pub rerun: bool,
    pub accept_proposal: bool,
}

pub struct MatchSummary {
    pub attempt: String,
    pub reused: bool,
    pub matches: usize,
    pub strict: usize,
}

pub struct SilentSummary {
    pub attempt: Option<String>,
    pub reused: bool,
    pub items: usize,
    pub matching_file: String,
    pub worktree: bool,
}

fn stored_output(layout: &Layout, manifest: &Manifest, attempt: &LlmAttempt) -> Result<String> {
    let output = format!("{}/{}", attempt.dir, llm::OUTPUT_FILE);
    manifest.verify_files(layout, &[&output])?;
    fs::read_to_string(layout.task_dir(&manifest.id).join(&output))
        .with_context(|| format!("cannot read {output}"))
}

fn field<'a>(item: &'a Value, name: &str, number: usize, what: &str) -> Result<&'a Value, String> {
    item.get(name)
        .ok_or(format!("{what} {number} has no `{name}`"))
}

fn number_field(item: &Value, name: &str, number: usize, what: &str) -> Result<usize, String> {
    field(item, name, number, what)?
        .as_u64()
        .map(|n| n as usize)
        .ok_or(format!(
            "{what} {number} has a `{name}` that is not a number"
        ))
}

fn text_field(item: &Value, name: &str, number: usize, what: &str) -> Result<String, String> {
    field(item, name, number, what)?
        .as_str()
        .map(|s| s.trim().to_string())
        .ok_or(format!("{what} {number} has a `{name}` that is not text"))
}

fn json_list<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(name)
        .and_then(Value::as_array)
        .ok_or(format!("the JSON has no `{name}` array"))
}

pub fn parse_json(output: &str) -> Result<Value, String> {
    let body = json_object(output).ok_or("the output contains no JSON object")?;
    serde_json::from_str(body).map_err(|e| format!("the output is not valid JSON: {e}"))
}

pub fn parse_matches(output: &str, items: usize, questions: usize) -> Result<Vec<Match>, String> {
    let value = parse_json(output)?;
    let mut matches = Vec::new();
    for (index, entry) in json_list(&value, "matches")?.iter().enumerate() {
        let number = index + 1;
        let kind = match text_field(entry, "type", number, "match")?
            .to_lowercase()
            .as_str()
        {
            "full" => MatchType::Full,
            "partial" => MatchType::Partial,
            other => {
                return Err(format!(
                    "match {number} has type `{other}`; use full or partial"
                ));
            }
        };
        let reading = match text_field(entry, "reading", number, "match")?
            .to_lowercase()
            .as_str()
        {
            "strict" => Reading::Strict,
            "lenient" => Reading::Lenient,
            other => {
                return Err(format!(
                    "match {number} has reading `{other}`; use strict or lenient"
                ));
            }
        };
        matches.push(Match {
            item: number_field(entry, "item", number, "match")?,
            question: number_field(entry, "question", number, "match")?,
            kind,
            reading,
            reason: text_field(entry, "reason", number, "match")?,
        });
    }
    validate_matches(&matches, items, questions)?;
    matches.sort_by_key(|m| (m.item, m.question));
    Ok(matches)
}

pub fn run_match(layout: &Layout, config: &Config, opts: StepOptions) -> Result<MatchSummary> {
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    let locked = load_locked(layout, &manifest)?;
    manifest.verify_files(layout, &[TASK_TEXT])?;
    let dir = layout.task_dir(&manifest.id);
    let task_text = fs::read(dir.join(TASK_TEXT))?;
    let items_json = serde_json::to_vec_pretty(&locked.items)?;
    // The matcher sees the marked blind rewrites, not the source questions, so
    // it cannot tell which variant asked what (DECISIONS.md, decision 18).
    let questions_json = serde_json::to_vec_pretty(&locked.questions)?;
    let mut combined = items_json.clone();
    combined.extend(&questions_json);
    let input = format!("match#{}", &sha256_bytes(&combined)[..16]);
    let (items, questions) = (locked.items.len(), locked.questions.len());

    let previous = llm::latest(&manifest, MATCH_STEP, &input).cloned();
    let (attempt, matches, reused) = match previous
        .filter(|a| a.state == LlmState::Done && !opts.rerun)
    {
        Some(attempt) => {
            let text = stored_output(layout, &manifest, &attempt)?;
            let matches = parse_matches(&text, items, questions).map_err(|e| {
                anyhow::anyhow!("the stored output of {} is not valid: {e}", attempt.dir)
            })?;
            (attempt, matches, true)
        }
        None => {
            let template = freeze.read_frozen(MATCH_PROMPT)?;
            let agent = open_agent(config, &freeze, opts.agent)?;
            let (attempt, result) = llm::run_step(
                layout,
                &freeze,
                &agent,
                &mut manifest,
                StepRequest {
                    step: MATCH_STEP,
                    input: &input,
                    staged: vec![
                        (TASK_INPUT.to_string(), task_text),
                        (ITEMS_INPUT.to_string(), items_json),
                        (QUESTIONS_INPUT.to_string(), questions_json),
                    ],
                    workdir: None,
                    own_worktree: None,
                },
                |inputs| {
                    render(
                        brief_body(&template),
                        &[
                            ("TASK_FILE", &path_text(&inputs.join(TASK_INPUT))),
                            ("ITEMS_FILE", &path_text(&inputs.join(ITEMS_INPUT))),
                            ("QUESTIONS_FILE", &path_text(&inputs.join(QUESTIONS_INPUT))),
                        ],
                    )
                },
                |output| parse_matches(output, items, questions),
            )?;
            match result {
                Ok(matches) => (attempt, matches, false),
                Err(reason) => bail!(
                    "the {MATCH_STEP} attempt {} was {}: {reason}; run `rsdd-eval match {}` again to retry as a new attempt",
                    attempt.dir,
                    attempt.state.describe(),
                    manifest.id
                ),
            }
        }
    };
    let strict = matches
        .iter()
        .filter(|m| m.reading == Reading::Strict)
        .count();
    let file = MatchingFile {
        schema: 1,
        task: manifest.id.clone(),
        attempt: attempt.dir.clone(),
        items: locked.items,
        questions: locked.questions,
        matches,
    };
    fs::create_dir_all(dir.join("scoring"))?;
    write_json(&dir.join(MATCHING_PROPOSED), &file)?;
    Ok(MatchSummary {
        attempt: attempt.dir,
        reused,
        matches: file.matches.len(),
        strict,
    })
}

pub fn load_matching(
    layout: &Layout,
    manifest: &Manifest,
    locked: &Locked,
    accept_proposal: bool,
) -> Result<(MatchingFile, &'static str, String)> {
    let dir = layout.task_dir(&manifest.id);
    let human = dir.join(MATCHING);
    let proposal = dir.join(MATCHING_PROPOSED);
    let (path, from, name) = match (human.is_file(), accept_proposal) {
        (true, _) => (human, "human", MATCHING),
        (false, true) => {
            if !proposal.is_file() {
                bail!(
                    "{MATCHING_PROPOSED} does not exist; run `rsdd-eval match {}` first",
                    manifest.id
                );
            }
            (proposal, "proposal", MATCHING_PROPOSED)
        }
        (false, false) => bail!(
            "{MATCHING} does not exist; copy {MATCHING_PROPOSED} to {MATCHING} and correct it, or accept the proposal unreviewed (`--accept-proposal` for silent, `--accept-proposals` for report)"
        ),
    };
    let file: MatchingFile = read_json(&path)?;
    if file.task != manifest.id {
        bail!("{name} belongs to task {}, not {}", file.task, manifest.id);
    }
    if file.items != locked.items {
        bail!(
            "{name} lists other reference items than {}; copy {MATCHING_PROPOSED} again",
            crate::task::REFERENCE
        );
    }
    validate_matches(&file.matches, locked.items.len(), locked.questions.len())
        .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
    let sha = sha256_file(&path)?;
    Ok((file, from, sha))
}

pub fn parse_silent(output: &str, expected: &[Item]) -> Result<Vec<SilentItem>, String> {
    let value = parse_json(output)?;
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    for (index, entry) in json_list(&value, "items")?.iter().enumerate() {
        let number = index + 1;
        let item = number_field(entry, "item", number, "entry")?;
        let reference = expected.iter().find(|i| i.item == item).ok_or(format!(
            "entry {number} names item {item}, which was not asked about"
        ))?;
        if !seen.insert(item) {
            return Err(format!("item {item} appears more than once"));
        }
        let verdict_text = text_field(entry, "verdict", number, "entry")?;
        let verdict = Verdict::parse(&verdict_text).ok_or(format!(
            "entry {number} has verdict `{verdict_text}`; use `decided silently`, `partly` or `not decided`"
        ))?;
        let explanation = text_field(entry, "explanation", number, "entry")?;
        if explanation.is_empty() {
            return Err(format!("entry {number} gives no explanation"));
        }
        let mut evidence = Vec::new();
        if let Some(list) = entry.get("evidence") {
            let list = list
                .as_array()
                .ok_or(format!("entry {number} has `evidence` that is not a list"))?;
            for cite in list {
                let path = cite
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .ok_or(format!("entry {number} cites evidence without a `path`"))?;
                let line = cite
                    .get("line")
                    .and_then(Value::as_u64)
                    .filter(|l| *l > 0)
                    .ok_or(format!("entry {number} cites {path} without a line number"))?;
                evidence.push(Evidence {
                    path: path.to_string(),
                    line: line as usize,
                });
            }
        }
        if verdict.needs_evidence() && evidence.is_empty() {
            return Err(format!(
                "entry {number} says `{verdict_text}` but cites no `path` and `line`"
            ));
        }
        found.push(SilentItem {
            item,
            text: reference.text.clone(),
            verdict,
            explanation,
            evidence,
        });
    }
    let missing: Vec<String> = expected
        .iter()
        .filter(|i| !seen.contains(&i.item))
        .map(|i| i.item.to_string())
        .collect();
    if !missing.is_empty() {
        return Err(format!("no verdict for item(s) {}", missing.join(", ")));
    }
    found.sort_by_key(|i| i.item);
    Ok(found)
}

pub fn rsdd_diff_path(manifest: &Manifest) -> Result<String> {
    let record = manifest
        .current_run(rsdd::VARIANT)
        .with_context(|| format!("task {} has no rsdd run", manifest.id))?;
    Ok(format!("{}/raw/{}", record.dir, rsdd::DIFF_FILE))
}

fn usable_worktree(layout: &Layout, manifest: &Manifest, diff: &[u8]) -> Option<PathBuf> {
    let path = layout.worktree(&manifest.id, rsdd::VARIANT);
    let base = manifest.source.base.as_deref()?;
    if !path.is_dir() {
        return None;
    }
    let current = worktree::capture_diff(&path, base).ok()?;
    (current == diff).then_some(path)
}

fn snapshot(
    layout: &Layout,
    manifest: &mut Manifest,
    worktree: &std::path::Path,
    diff: &[u8],
) -> Result<()> {
    let path = layout.task_dir(&manifest.id).join(RSDD_FILES);
    if path.exists() {
        return Ok(());
    }
    let map = DiffMap::parse(&String::from_utf8_lossy(diff));
    let mut files = std::collections::BTreeMap::new();
    for name in map.files.keys() {
        let file = worktree.join(name);
        if file.is_file() {
            let text = fs::read(&file)?;
            files.insert(name.clone(), String::from_utf8_lossy(&text).lines().count());
        }
    }
    let snapshot = RsddFiles {
        schema: 1,
        task: manifest.id.clone(),
        diff_sha256: sha256_bytes(diff),
        files,
    };
    let mut bytes = serde_json::to_vec_pretty(&snapshot)?;
    bytes.push(b'\n');
    let sha = write_raw(&path, &bytes)?;
    manifest.files.insert(RSDD_FILES.to_string(), sha);
    manifest.save(layout)?;
    Ok(())
}

pub fn run_silent(layout: &Layout, config: &Config, opts: StepOptions) -> Result<SilentSummary> {
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    let locked = load_locked(layout, &manifest)?;
    let (matching, from, matching_sha) =
        load_matching(layout, &manifest, &locked, opts.accept_proposal)?;
    let matching_file = if from == "human" {
        MATCHING
    } else {
        MATCHING_PROPOSED
    };
    let uncovered = uncovered_by_rsdd(&locked, &matching.matches);
    let diff_rel = rsdd_diff_path(&manifest)?;
    manifest.verify_files(layout, &[TASK_TEXT, &diff_rel])?;
    let dir = layout.task_dir(&manifest.id);
    let diff = fs::read(dir.join(&diff_rel))?;
    fs::create_dir_all(dir.join("scoring"))?;
    let worktree = usable_worktree(layout, &manifest, &diff);
    if let Some(path) = &worktree {
        snapshot(layout, &mut manifest, path, &diff)?;
    }
    let mut file = SilentFile {
        schema: 1,
        task: manifest.id.clone(),
        attempt: None,
        matching_file: matching_file.to_string(),
        matching_sha256: matching_sha,
        worktree: worktree.as_ref().map(|p| p.display().to_string()),
        violations: Vec::new(),
        items: Vec::new(),
    };
    let mut reused = false;
    if !uncovered.is_empty() {
        let items_json = serde_json::to_vec_pretty(&uncovered)?;
        let mut combined = items_json.clone();
        combined.extend(&diff);
        let input = format!("silent#{}", &sha256_bytes(&combined)[..16]);
        let previous = llm::latest(&manifest, SILENT_STEP, &input).cloned();
        let (attempt, items) = match previous.filter(|a| a.state == LlmState::Done && !opts.rerun) {
            Some(attempt) => {
                let text = stored_output(layout, &manifest, &attempt)?;
                let items = parse_silent(&text, &uncovered).map_err(|e| {
                    anyhow::anyhow!("the stored output of {} is not valid: {e}", attempt.dir)
                })?;
                reused = true;
                (attempt, items)
            }
            None => {
                let template = freeze.read_frozen(SILENT_PROMPT)?;
                let agent = open_agent(config, &freeze, opts.agent)?;
                let task_text = fs::read(dir.join(TASK_TEXT))?;
                let repo_text = worktree
                    .as_ref()
                    .map_or_else(|| NO_WORKTREE.to_string(), |p| path_text(p));
                let (attempt, result) = llm::run_step(
                    layout,
                    &freeze,
                    &agent,
                    &mut manifest,
                    StepRequest {
                        step: SILENT_STEP,
                        input: &input,
                        staged: vec![
                            (TASK_INPUT.to_string(), task_text),
                            (ITEMS_INPUT.to_string(), items_json),
                            (DIFF_INPUT.to_string(), diff.clone()),
                        ],
                        workdir: worktree.clone(),
                        own_worktree: Some(rsdd::VARIANT),
                    },
                    |inputs| {
                        render(
                            brief_body(&template),
                            &[
                                ("TASK_FILE", &path_text(&inputs.join(TASK_INPUT))),
                                ("ITEMS_FILE", &path_text(&inputs.join(ITEMS_INPUT))),
                                ("DIFF_FILE", &path_text(&inputs.join(DIFF_INPUT))),
                                ("REPO_DIR", &repo_text),
                            ],
                        )
                    },
                    |output| parse_silent(output, &uncovered),
                )?;
                if let Some(path) = &worktree
                    && usable_worktree(layout, &manifest, &diff).is_none()
                {
                    file.violations.push(format!(
                        "the {SILENT_STEP} session ({}) changed the rsdd worktree {}",
                        attempt.dir,
                        path.display()
                    ));
                }
                match result {
                    Ok(items) => (attempt, items),
                    Err(reason) => bail!(
                        "the {SILENT_STEP} attempt {} was {}: {reason}; run `rsdd-eval silent {}` again to retry as a new attempt",
                        attempt.dir,
                        attempt.state.describe(),
                        manifest.id
                    ),
                }
            }
        };
        file.attempt = Some(attempt.dir);
        file.items = items;
    }
    write_json(&dir.join(SILENT_PROPOSED), &file)?;
    Ok(SilentSummary {
        attempt: file.attempt.clone(),
        reused,
        items: file.items.len(),
        matching_file: matching_file.to_string(),
        worktree: worktree.is_some(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_output_is_validated() {
        let ok = r#"{"matches": [{"item": 2, "question": 3, "type": "partial", "reading": "lenient", "reason": "same key"}, {"item": 1, "question": 1, "type": "Full", "reading": "strict", "reason": "r"}]}"#;
        let matches = parse_matches(ok, 2, 3).unwrap();
        assert_eq!(matches[0].item, 1);
        assert_eq!(matches[0].kind, MatchType::Full);
        assert_eq!(matches[1].reading, Reading::Lenient);
        let cases = [
            (
                r#"{"matches": [{"item": 3, "question": 1, "type": "full", "reading": "strict", "reason": "r"}]}"#,
                "item 3",
            ),
            (
                r#"{"matches": [{"item": 1, "question": 4, "type": "full", "reading": "strict", "reason": "r"}]}"#,
                "question 4",
            ),
            (
                r#"{"matches": [{"item": 1, "question": 1, "type": "some", "reading": "strict", "reason": "r"}]}"#,
                "full or partial",
            ),
            (
                r#"{"matches": [{"item": 1, "question": 1, "type": "full", "reading": "strict", "reason": " "}]}"#,
                "no reason",
            ),
            (r#"{"nothing": 1}"#, "`matches`"),
        ];
        for (output, expected) in cases {
            let error = parse_matches(output, 2, 3).unwrap_err();
            assert!(error.contains(expected), "{output}: {error}");
        }
    }

    #[test]
    fn silent_output_needs_a_verdict_per_item_and_evidence_for_decisions() {
        let items = vec![
            Item {
                item: 2,
                text: "Key".to_string(),
            },
            Item {
                item: 4,
                text: "Residents".to_string(),
            },
        ];
        let ok = r#"{"items": [{"item": 4, "verdict": "decided silently", "explanation": "only 10 or 12 digits", "evidence": [{"path": "a.py", "line": 3}]}, {"item": 2, "verdict": "not decided", "explanation": "nothing"}]}"#;
        let found = parse_silent(ok, &items).unwrap();
        assert_eq!(found[0].item, 2);
        assert_eq!(found[1].verdict, Verdict::DecidedSilently);
        assert_eq!(found[1].text, "Residents");
        let missing = r#"{"items": [{"item": 4, "verdict": "partly", "explanation": "x", "evidence": [{"path": "a.py", "line": 3}]}]}"#;
        assert!(
            parse_silent(missing, &items)
                .unwrap_err()
                .contains("item(s) 2")
        );
        let bare = r#"{"items": [{"item": 4, "verdict": "partly", "explanation": "x"}, {"item": 2, "verdict": "not decided", "explanation": "x"}]}"#;
        assert!(parse_silent(bare, &items).unwrap_err().contains("cites no"));
        let other = r#"{"items": [{"item": 1, "verdict": "partly", "explanation": "x"}]}"#;
        assert!(
            parse_silent(other, &items)
                .unwrap_err()
                .contains("not asked about")
        );
    }
}
