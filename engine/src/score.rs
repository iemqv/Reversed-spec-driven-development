use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::blind::{BLIND, KEY, KeyFile, MARKS};
use crate::config::Layout;
use crate::mark::{IMPORTANT, MarksFile, parse_blind};
use crate::reference::{self, Item};
use crate::task::{Manifest, REFERENCE, VARIANTS};
use crate::util::read_json;

pub const MATCHING_PROPOSED: &str = "scoring/matching.proposed.json";
pub const MATCHING: &str = "scoring/matching.json";
pub const SILENT_PROPOSED: &str = "scoring/silent.proposed.json";
pub const SILENT: &str = "scoring/silent.json";
pub const RSDD_FILES: &str = "scoring/rsdd-files.json";
pub const THREATS: &str = "scoring/threats.md";
pub const SCORING: &str = "scoring/scoring.json";
pub const REPORT: &str = "scoring/report.md";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchType {
    Full,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reading {
    Strict,
    Lenient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub item: usize,
    pub question: usize,
    #[serde(rename = "type")]
    pub kind: MatchType,
    pub reading: Reading,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionText {
    pub number: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatchingFile {
    pub schema: u32,
    pub task: String,
    pub attempt: String,
    pub items: Vec<Item>,
    pub questions: Vec<QuestionText>,
    pub matches: Vec<Match>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    #[serde(rename = "decided silently")]
    DecidedSilently,
    #[serde(rename = "partly")]
    Partly,
    #[serde(rename = "not decided")]
    NotDecided,
}

impl Verdict {
    pub fn parse(text: &str) -> Option<Verdict> {
        match text.trim().to_lowercase().as_str() {
            "decided silently" => Some(Verdict::DecidedSilently),
            "partly" => Some(Verdict::Partly),
            "not decided" => Some(Verdict::NotDecided),
            _ => None,
        }
    }

    pub fn sentence(self) -> &'static str {
        match self {
            Verdict::DecidedSilently => "Decided silently.",
            Verdict::Partly => "Partly decided silently.",
            Verdict::NotDecided => "Not decided as such.",
        }
    }

    pub fn needs_evidence(self) -> bool {
        self != Verdict::NotDecided
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub path: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SilentItem {
    pub item: usize,
    pub text: String,
    pub verdict: Verdict,
    pub explanation: String,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SilentFile {
    pub schema: u32,
    pub task: String,
    pub attempt: Option<String>,
    pub matching_file: String,
    pub matching_sha256: String,
    pub worktree: Option<String>,
    pub violations: Vec<String>,
    pub items: Vec<SilentItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RsddFiles {
    pub schema: u32,
    pub task: String,
    pub diff_sha256: String,
    pub files: BTreeMap<String, usize>,
}

pub struct Locked {
    pub questions: Vec<QuestionText>,
    pub key: KeyFile,
    pub important: BTreeMap<usize, bool>,
    pub variants: BTreeMap<usize, Vec<String>>,
    pub items: Vec<Item>,
}

impl Locked {
    pub fn asked_by(&self, variant: &str) -> BTreeSet<usize> {
        self.variants
            .iter()
            .filter(|(_, vs)| vs.iter().any(|v| v == variant))
            .map(|(n, _)| *n)
            .collect()
    }

    pub fn source_count(&self) -> usize {
        self.key.questions.iter().map(|q| q.sources.len()).sum()
    }
}

pub fn variant_of(source: &str) -> Option<&'static str> {
    let (prefix, number) = source.rsplit_once('-')?;
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    VARIANTS.iter().copied().find(|v| *v == prefix)
}

pub fn require_locked(manifest: &Manifest) -> Result<()> {
    if manifest
        .marking
        .as_ref()
        .and_then(|m| m.lock.as_ref())
        .is_none()
    {
        bail!(
            "the marks of task {} are not locked; run `rsdd-eval mark {} --lock` first",
            manifest.id,
            manifest.id
        );
    }
    Ok(())
}

pub fn load_locked(layout: &Layout, manifest: &Manifest) -> Result<Locked> {
    require_locked(manifest)?;
    manifest.verify_files(layout, &[REFERENCE, BLIND, KEY, MARKS])?;
    let dir = layout.task_dir(&manifest.id);
    let blind = parse_blind(&fs::read_to_string(dir.join(BLIND))?);
    let total = blind.len();
    if blind.iter().enumerate().any(|(i, q)| q.number != i + 1) {
        bail!("{BLIND} does not hold questions 1 to {total}");
    }
    let key: KeyFile = read_json(&dir.join(KEY))?;
    let mut variants = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for entry in &key.questions {
        if entry.number == 0 || entry.number > total {
            bail!(
                "{KEY} names blind question {}, which does not exist",
                entry.number
            );
        }
        let mut found = Vec::new();
        let mut own = BTreeSet::new();
        for source in &entry.sources {
            // A repeat under the same blind question is a kept occurrence
            // (an imported interactive repeat, DECISIONS.md, decision 24);
            // a source under two blind questions is still an error.
            if own.insert(source.clone()) && !seen.insert(source.clone()) {
                bail!("{KEY} lists source question {source} more than once");
            }
            let variant = variant_of(source).with_context(|| {
                format!("{KEY}: source question id `{source}` names no variant")
            })?;
            if !found.contains(&variant) {
                found.push(variant);
            }
        }
        if found.is_empty() {
            bail!(
                "{KEY}: blind question {} has no source question",
                entry.number
            );
        }
        found.sort_by_key(|v| VARIANTS.iter().position(|k| k == v));
        if variants
            .insert(entry.number, found.iter().map(|v| v.to_string()).collect())
            .is_some()
        {
            bail!("{KEY} lists blind question {} twice", entry.number);
        }
    }
    if variants.len() != total {
        bail!("{KEY} does not map every blind question 1 to {total}");
    }
    let marks = MarksFile::parse(&fs::read_to_string(dir.join(MARKS))?);
    let mut important = BTreeMap::new();
    for number in 1..=total {
        let mark = marks
            .valid_mark(number)
            .with_context(|| format!("{MARKS} has no valid mark for question {number}"))?;
        important.insert(number, mark == IMPORTANT);
    }
    let items = reference::parse(&fs::read_to_string(dir.join(REFERENCE))?)?;
    Ok(Locked {
        questions: blind
            .into_iter()
            .map(|q| QuestionText {
                number: q.number,
                text: q.body,
            })
            .collect(),
        key,
        important,
        variants,
        items,
    })
}

pub fn validate_matches(matches: &[Match], items: usize, questions: usize) -> Result<(), String> {
    let mut pairs = BTreeSet::new();
    for (index, m) in matches.iter().enumerate() {
        let number = index + 1;
        if m.item == 0 || m.item > items {
            return Err(format!(
                "match {number} names reference item {}, which does not exist",
                m.item
            ));
        }
        if m.question == 0 || m.question > questions {
            return Err(format!(
                "match {number} names blind question {}, which does not exist",
                m.question
            ));
        }
        if m.reason.trim().is_empty() {
            return Err(format!("match {number} gives no reason"));
        }
        if !pairs.insert((m.item, m.question)) {
            return Err(format!(
                "item {} and question {} are matched more than once",
                m.item, m.question
            ));
        }
    }
    Ok(())
}

pub fn covered(
    locked: &Locked,
    matches: &[Match],
    variant: &str,
    lenient: bool,
) -> BTreeSet<usize> {
    let asked = locked.asked_by(variant);
    matches
        .iter()
        .filter(|m| asked.contains(&m.question) && (lenient || m.reading == Reading::Strict))
        .map(|m| m.item)
        .collect()
}

pub fn not_on_list(locked: &Locked, matches: &[Match], variant: &str, lenient: bool) -> usize {
    locked
        .asked_by(variant)
        .into_iter()
        .filter(|n| locked.important[n])
        .filter(|n| {
            !matches
                .iter()
                .any(|m| m.question == *n && (lenient || m.reading == Reading::Strict))
        })
        .count()
}

pub fn uncovered_by_rsdd(locked: &Locked, matches: &[Match]) -> Vec<Item> {
    let covered = covered(locked, matches, "rsdd", false);
    locked
        .items
        .iter()
        .filter(|i| !covered.contains(&i.item))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct DiffMap {
    pub files: BTreeMap<String, Vec<(usize, usize)>>,
    pub deleted: BTreeSet<String>,
}

impl DiffMap {
    pub fn parse(diff: &str) -> DiffMap {
        let mut map = DiffMap::default();
        let mut old: Option<String> = None;
        let mut current: Option<String> = None;
        for line in diff.lines() {
            if line.starts_with("diff --git") {
                old = None;
                current = None;
                continue;
            }
            if let Some(path) = line.strip_prefix("--- ") {
                old = path.strip_prefix("a/").map(|p| p.trim_end().to_string());
                continue;
            }
            if let Some(path) = line.strip_prefix("+++ ") {
                let path = path.trim_end();
                if path == "/dev/null" {
                    if let Some(old) = old.take() {
                        map.deleted.insert(old);
                    }
                    current = None;
                } else {
                    let path = path.strip_prefix("b/").unwrap_or(path).to_string();
                    map.files.entry(path.clone()).or_default();
                    current = Some(path);
                }
                continue;
            }
            if let (Some(header), Some(path)) = (line.strip_prefix("@@ "), &current)
                && let Some(range) = new_range(header)
            {
                map.files.entry(path.clone()).or_default().push(range);
            }
        }
        map
    }

    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.deleted.contains(path)
    }

    pub fn in_hunk(&self, path: &str, line: usize) -> bool {
        self.files
            .get(path)
            .is_some_and(|ranges| ranges.iter().any(|(a, b)| line >= *a && line <= *b))
    }
}

fn new_range(header: &str) -> Option<(usize, usize)> {
    let plus = header.split_whitespace().find(|p| p.starts_with('+'))?;
    let mut parts = plus[1..].split(',');
    let start: usize = parts.next()?.parse().ok()?;
    let count: usize = match parts.next() {
        Some(c) => c.parse().ok()?,
        None => 1,
    };
    if count == 0 {
        return None;
    }
    Some((start, start + count - 1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvidenceCheck {
    InDiff,
    InWorktree,
    NotInDiff,
    PastEndOfFile,
    NotChecked,
}

impl EvidenceCheck {
    pub fn describe(self) -> &'static str {
        match self {
            EvidenceCheck::InDiff => "a changed line in rsdd.diff",
            EvidenceCheck::InWorktree => "a line of a changed file in the rsdd worktree at capture",
            EvidenceCheck::NotInDiff => "the file is not in rsdd.diff",
            EvidenceCheck::PastEndOfFile => "the line is past the end of the file at capture",
            EvidenceCheck::NotChecked => "not checked: no snapshot of the rsdd worktree",
        }
    }

    pub fn is_problem(self) -> bool {
        matches!(
            self,
            EvidenceCheck::NotInDiff | EvidenceCheck::PastEndOfFile
        )
    }
}

pub fn check_evidence(
    diff: &DiffMap,
    files: Option<&RsddFiles>,
    evidence: &Evidence,
) -> EvidenceCheck {
    if !diff.contains(&evidence.path) {
        return EvidenceCheck::NotInDiff;
    }
    if diff.in_hunk(&evidence.path, evidence.line) {
        return EvidenceCheck::InDiff;
    }
    match files.and_then(|f| f.files.get(&evidence.path)) {
        Some(count) if evidence.line >= 1 && evidence.line <= *count => EvidenceCheck::InWorktree,
        Some(_) => EvidenceCheck::PastEndOfFile,
        None => EvidenceCheck::NotChecked,
    }
}

pub fn share_percent(important: usize, asked: usize) -> Option<u32> {
    if asked == 0 {
        return None;
    }
    Some(((200 * important + asked) / (2 * asked)) as u32)
}

pub fn share_text(share: Option<u32>) -> String {
    share.map_or_else(|| "n/a".to_string(), |s| format!("{s}%"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_round_half_up_and_empty_variants_are_not_scored() {
        assert_eq!(share_percent(1, 6), Some(17));
        assert_eq!(share_percent(1, 4), Some(25));
        assert_eq!(share_percent(4, 4), Some(100));
        assert_eq!(share_percent(1, 8), Some(13));
        assert_eq!(share_percent(0, 0), None);
        assert_eq!(share_text(None), "n/a");
    }

    #[test]
    fn source_ids_name_their_variant() {
        assert_eq!(variant_of("grill-12"), Some("grill"));
        assert_eq!(variant_of("rsdd-1"), Some("rsdd"));
        assert_eq!(variant_of("rsdd-x"), None);
        assert_eq!(variant_of("other-1"), None);
    }

    #[test]
    fn evidence_is_checked_against_the_diff_and_the_snapshot() {
        let diff = "diff --git a/a.py b/a.py\n--- a/a.py\n+++ b/a.py\n@@ -1,3 +10,4 @@\n x\n+y\ndiff --git a/new.py b/new.py\n--- /dev/null\n+++ b/new.py\n@@ -0,0 +1,2 @@\n+a\n+b\ndiff --git a/gone.py b/gone.py\n--- a/gone.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
        let map = DiffMap::parse(diff);
        assert!(map.contains("gone.py"));
        let files = RsddFiles {
            schema: 1,
            task: "t".to_string(),
            diff_sha256: String::new(),
            files: [("a.py".to_string(), 40)].into_iter().collect(),
        };
        let at = |path: &str, line| Evidence {
            path: path.to_string(),
            line,
        };
        assert_eq!(
            check_evidence(&map, Some(&files), &at("a.py", 12)),
            EvidenceCheck::InDiff
        );
        assert_eq!(
            check_evidence(&map, Some(&files), &at("a.py", 30)),
            EvidenceCheck::InWorktree
        );
        assert_eq!(
            check_evidence(&map, Some(&files), &at("a.py", 41)),
            EvidenceCheck::PastEndOfFile
        );
        assert_eq!(
            check_evidence(&map, None, &at("a.py", 30)),
            EvidenceCheck::NotChecked
        );
        assert_eq!(
            check_evidence(&map, None, &at("new.py", 2)),
            EvidenceCheck::InDiff
        );
        assert_eq!(
            check_evidence(&map, None, &at("b.py", 1)),
            EvidenceCheck::NotInDiff
        );
    }
}
