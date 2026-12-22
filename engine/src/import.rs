use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::blind::{BLIND, BlindRecord, KEY, KeyEntry, KeyFile, MARKS, RATER_KIND};
use crate::collect::{Question, QuestionsFile, Source as QuestionSource};
use crate::config::Layout;
use crate::freeze;
use crate::mark::{IMPORTANT, MarkLock, MarkingRecord, NOT_IMPORTANT};
use crate::reference;
use crate::sections::decision_section;
use crate::task::{
    self, Manifest, QUESTIONS, REFERENCE, RunRecord, RunState, Source, TASK_TEXT, ToolInfo,
    VARIANTS, VariantRuns,
};
use crate::util::{TOOL_VERSION, now, seal_dir, validate_id, write_json, write_raw};
use crate::worktree;

pub const KIND: &str = "import";
pub const REQUIRED: &[&str] = &[
    "grill.md",
    "control.md",
    "rsdd.md",
    "blind.md",
    "marks.md",
    "key.json",
    "my-list.md",
    "rsdd.diff",
];
pub const OPTIONAL: &[&str] = &["matching.md", "scoring.md", "notes.md"];
const DIFF_FILE: &str = "rsdd.diff";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportRecord {
    pub imported_at: String,
    pub from: PathBuf,
    pub order: Vec<String>,
    pub model: Option<String>,
    pub agent: Option<String>,
    pub files: BTreeMap<String, String>,
    pub notes: Vec<String>,
}

pub struct ImportArgs<'a> {
    pub id: &'a str,
    pub from: &'a Path,
    pub order: &'a str,
    pub task: Option<&'a Path>,
    pub model: Option<&'a str>,
    pub agent: Option<&'a str>,
    pub repo: Option<&'a Path>,
    pub base: Option<&'a str>,
}

pub struct ImportSummary {
    pub index: u32,
    pub blind: usize,
    pub sources: usize,
    pub important: usize,
    pub notes: Vec<String>,
}

pub fn variant_alias(text: &str) -> Option<&'static str> {
    match text
        .trim()
        .trim_matches(|c: char| matches!(c, '-' | '_' | '#' | '.' | ':' | ' '))
        .to_lowercase()
        .as_str()
    {
        "grill" | "grill-me" | "grill_me" | "grillme" | "g" => Some("grill"),
        "control" | "ctrl" | "k" | "c" => Some("control"),
        "rsdd" | "r" => Some("rsdd"),
        _ => None,
    }
}

pub fn parse_order(text: &str) -> Result<Vec<String>> {
    let order: Vec<&'static str> = text
        .split([',', ' ', '/'])
        .filter(|p| !p.trim().is_empty())
        .map(|p| variant_alias(p).with_context(|| format!("unknown variant `{p}` in --order")))
        .collect::<Result<_>>()?;
    let unique: BTreeSet<&str> = order.iter().copied().collect();
    if order.len() != 3 || unique.len() != 3 {
        bail!("--order must name each of grill (G), rsdd (R) and control (K) once, e.g. G,R,K");
    }
    Ok(order.iter().map(|v| v.to_string()).collect())
}

pub fn parse_source(text: &str) -> Option<(&'static str, usize)> {
    let text = text.trim();
    let split = text.find(|c: char| c.is_ascii_digit())?;
    let (prefix, digits) = text.split_at(split);
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let number: usize = digits.parse().ok()?;
    (number > 0).then_some(())?;
    Some((variant_alias(prefix)?, number))
}

fn variant_of_file(text: &str) -> Option<&'static str> {
    let name = Path::new(text.trim()).file_name()?.to_str()?;
    let stem = name.strip_suffix(".md")?;
    variant_alias(stem)
}

fn as_number(value: &Value) -> Option<usize> {
    match value {
        Value::Number(n) => n.as_u64().map(|n| n as usize),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn first<'a>(object: &'a serde_json::Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|n| object.get(*n))
}

fn sources_of(value: &Value) -> Result<Vec<(&'static str, usize)>> {
    match value {
        Value::String(s) => {
            Ok(vec![parse_source(s).with_context(|| {
                format!("cannot read source question `{s}`")
            })?])
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.extend(sources_of(item)?);
            }
            Ok(out)
        }
        Value::Object(object) => {
            let named = first(object, &["variant", "method"]).and_then(Value::as_str);
            let file = first(object, &["source", "file", "id"]).and_then(Value::as_str);
            let number = first(object, &["number", "question", "n", "index", "rank"])
                .and_then(as_number)
                .or_else(|| object.get("id").and_then(as_number));
            if let Some(variant) = named.and_then(variant_alias) {
                let number =
                    number.context("a source question in the key has a variant but no number")?;
                return Ok(vec![(variant, number)]);
            }
            if let Some(variant) = file.and_then(variant_of_file) {
                let number = number.with_context(|| {
                    format!(
                        "a source question from `{}` in the key has no number",
                        file.unwrap_or_default()
                    )
                })?;
                return Ok(vec![(variant, number)]);
            }
            if let Some(id) = file {
                return Ok(vec![
                    parse_source(id)
                        .with_context(|| format!("cannot read source question `{id}`"))?,
                ]);
            }
            if let Some(variant) = named {
                bail!("unknown variant `{variant}` in the key");
            }
            let mut out = Vec::new();
            for (name, numbers) in object {
                let variant = variant_alias(name)
                    .with_context(|| format!("cannot read `{name}` in the key as a variant"))?;
                let list = match numbers {
                    Value::Array(items) => items.iter().collect::<Vec<_>>(),
                    other => vec![other],
                };
                for number in list {
                    out.push((
                        variant,
                        as_number(number)
                            .with_context(|| format!("`{name}` in the key lists a non-number"))?,
                    ));
                }
            }
            Ok(out)
        }
        other => bail!("cannot read `{other}` in the key as source questions"),
    }
}

pub fn parse_key(value: &Value) -> Result<BTreeMap<usize, Vec<(&'static str, usize)>>> {
    let mut key: BTreeMap<usize, Vec<(&'static str, usize)>> = BTreeMap::new();
    match value {
        Value::Array(entries) => {
            for (index, entry) in entries.iter().enumerate() {
                let object = entry
                    .as_object()
                    .with_context(|| format!("key entry {} is not an object", index + 1))?;
                let number = first(object, &["number", "blind", "n", "id", "question"])
                    .and_then(as_number)
                    .with_context(|| {
                        format!("key entry {} has no blind question number", index + 1)
                    })?;
                let sources = first(object, &["sources", "source", "members", "from", "origin"])
                    .with_context(|| format!("key entry {} has no source questions", index + 1))?;
                key.entry(number).or_default().extend(sources_of(sources)?);
            }
        }
        Value::Object(object) => {
            if let Some(inner) = object.get("questions").filter(|v| v.is_array()) {
                return parse_key(inner);
            }
            if object.len() == 1 {
                let (name, inner) = object.iter().next().expect("one entry");
                if name.trim().parse::<usize>().is_err()
                    && parse_source(name).is_none()
                    && (inner.is_object() || inner.is_array())
                {
                    return parse_key(inner);
                }
            }
            let inverted = object
                .iter()
                .all(|(name, value)| parse_source(name).is_some() && as_number(value).is_some());
            for (name, value) in object {
                if inverted {
                    let source = parse_source(name).expect("checked");
                    key.entry(as_number(value).expect("checked"))
                        .or_default()
                        .push(source);
                    continue;
                }
                let number: usize = name.trim().parse().with_context(|| {
                    format!("key `{name}` is neither a blind question number nor a source question")
                })?;
                key.entry(number).or_default().extend(sources_of(value)?);
            }
        }
        _ => bail!("key.json is neither an object nor a list"),
    }
    Ok(key)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberedBlock {
    pub number: usize,
    pub first_line: usize,
    pub last_line: usize,
    pub title: String,
    pub body: String,
}

fn heading_number(line: &str) -> Option<(usize, usize, String)> {
    let trimmed = line.trim_start();
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    if level == 0 {
        return None;
    }
    let rest = trimmed[level..].trim();
    let rest = strip_question_word(rest);
    let (number, after) = leading_number(rest)?;
    Some((level, number, after))
}

fn strip_question_word(text: &str) -> &str {
    let lower = text.to_lowercase();
    if lower.starts_with("question ") {
        return text[9..].trim_start();
    }
    if lower.starts_with('q') && text[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return &text[1..];
    }
    text
}

fn leading_number(text: &str) -> Option<(usize, String)> {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let number = text[..digits].parse().ok()?;
    let after = &text[digits..];
    if let Some(c) = after.chars().next()
        && !matches!(c, '.' | ')' | ':' | ' ' | '\t' | '*')
    {
        return None;
    }
    let after = after.trim_start_matches(['.', ')', ':', '*']).trim();
    Some((number, after.to_string()))
}

fn list_number(line: &str) -> Option<(usize, String)> {
    if line.starts_with(char::is_whitespace) {
        return None;
    }
    let (number, after) = leading_number(line)?;
    let digits = number.to_string().len();
    let marker = line[digits..].chars().next()?;
    matches!(marker, '.' | ')').then_some((number, after))
}

pub fn numbered_blocks(text: &str) -> Vec<NumberedBlock> {
    let lines: Vec<&str> = text.lines().collect();
    let headings: Vec<(usize, usize, usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| heading_number(l).map(|(lvl, n, t)| (i, lvl, n, t)))
        .collect();
    let mut blocks = Vec::new();
    if !headings.is_empty() {
        for (index, level, number, title) in headings {
            let mut end = lines.len();
            for (j, line) in lines.iter().enumerate().skip(index + 1) {
                let trimmed = line.trim_start();
                let hashes = trimmed.chars().take_while(|c| *c == '#').count();
                if hashes > 0 && (hashes <= level || heading_number(line).is_some()) {
                    end = j;
                    break;
                }
            }
            blocks.push(block(&lines, index, end, number, title));
        }
        return blocks;
    }
    let starts: Vec<(usize, usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, l)| list_number(l).map(|(n, t)| (i, n, t)))
        .collect();
    for (position, (index, number, title)) in starts.iter().enumerate() {
        let limit = starts
            .get(position + 1)
            .map_or(lines.len(), |(next, _, _)| *next);
        let end = (index + 1..limit)
            .find(|j| lines[*j].trim_start().starts_with('#'))
            .unwrap_or(limit);
        blocks.push(block(&lines, *index, end, *number, title.clone()));
    }
    blocks
}

fn block(lines: &[&str], start: usize, end: usize, number: usize, title: String) -> NumberedBlock {
    let mut last = end;
    while last > start + 1 && lines[last - 1].trim().is_empty() {
        last -= 1;
    }
    let rest: Vec<&str> = lines[start + 1..last].to_vec();
    let indent = rest
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut body_lines: Vec<String> = Vec::new();
    if !title.is_empty() {
        body_lines.push(title.clone());
    }
    for line in rest {
        body_lines.push(if line.len() >= indent {
            line[indent..].to_string()
        } else {
            line.trim_start().to_string()
        });
    }
    NumberedBlock {
        number,
        first_line: start + 1,
        last_line: last,
        title,
        body: body_lines.join("\n").trim().to_string(),
    }
}

fn is_positive_word(word: &str) -> bool {
    word == "important" || word.starts_with("важн")
}

fn is_negative_word(word: &str) -> bool {
    word == "unimportant" || word.starts_with("неважн")
}

fn is_negation(word: &str) -> bool {
    matches!(word, "not" | "не")
}

// A line is read only when every mark on it is a clean phrase that stands
// alone between separators: `important`, `not important`, `unimportant` or
// their Russian forms. Modifiers ("not very important", "не очень важно"), a
// stray negation, or marks of both kinds make the line unclear, and the
// import refuses rather than guess (DECISIONS.md, decision 21).
pub fn mark_in(text: &str) -> Result<Option<bool>, ()> {
    let lower = text.to_lowercase();
    let mut values = Vec::new();
    for segment in lower.split(|c: char| !c.is_alphabetic() && !c.is_whitespace()) {
        let words: Vec<&str> = segment.split_whitespace().collect();
        let marks = words
            .iter()
            .filter(|w| is_positive_word(w) || is_negative_word(w))
            .count();
        let value = match words.as_slice() {
            [w] if is_positive_word(w) => Some(true),
            [w] if is_negative_word(w) => Some(false),
            [n, w] if is_negation(n) && is_positive_word(w) => Some(false),
            _ if marks > 0 || words.iter().any(|w| is_negation(w)) => return Err(()),
            _ => None,
        };
        values.extend(value);
    }
    match values.first() {
        Some(first) if values.iter().any(|v| v != first) => Err(()),
        first => Ok(first.copied()),
    }
}

pub fn strip_inline_mark(body: &str) -> (String, Option<bool>) {
    let trimmed = body.trim_end();
    let mut tokens: Vec<(usize, &str)> = Vec::new();
    let mut start = None;
    for (i, c) in trimmed.char_indices() {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                tokens.push((s, &trimmed[s..i]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push((s, &trimmed[s..]));
    }
    let word = |token: &str| {
        token
            .trim_matches(|c: char| !c.is_alphabetic())
            .to_lowercase()
    };
    let Some(&(last_at, last)) = tokens.last().filter(|_| tokens.len() > 1) else {
        return (trimmed.to_string(), None);
    };
    let last_word = word(last);
    if !(is_positive_word(&last_word) || is_negative_word(&last_word)) {
        return (trimmed.to_string(), None);
    }
    let mut cut = last_at;
    let mut value = is_positive_word(&last_word);
    if value
        && tokens.len() > 1
        && matches!(word(tokens[tokens.len() - 2].1).as_str(), "not" | "не")
    {
        cut = tokens[tokens.len() - 2].0;
        value = false;
    }
    (trimmed[..cut].trim_end().to_string(), Some(value))
}

pub fn parse_marks(text: &str) -> Result<BTreeMap<usize, bool>> {
    let mut marks = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim().trim_start_matches(|c: char| {
            matches!(c, '|' | '-' | '*' | '#' | '>') || c.is_whitespace()
        });
        let trimmed = strip_question_word(trimmed);
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            continue;
        }
        let rest = &trimmed[digits..];
        if rest.starts_with(|c: char| c.is_alphanumeric()) {
            continue;
        }
        let number: usize = trimmed[..digits].parse()?;
        let Ok(mark) = mark_in(rest) else {
            bail!(
                "marks.md line {} is unclear: `{}`; write `important` or `not important`",
                index + 1,
                line.trim()
            );
        };
        let Some(value) = mark else {
            continue;
        };
        if marks.insert(number, value).is_some() {
            bail!("marks.md marks question {number} more than once");
        }
    }
    Ok(marks)
}

fn variant_questions(
    variant: &str,
    text: &str,
    numbers: &BTreeSet<usize>,
) -> (Vec<Question>, Vec<usize>) {
    let section = decision_section(text);
    let blocks: BTreeMap<usize, (usize, usize, String)> =
        if section.found && !section.blocks.is_empty() && variant != "grill" {
            section
                .blocks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    (
                        b.number.map_or(i + 1, |n| n as usize),
                        (b.first_line, b.last_line, b.text.clone()),
                    )
                })
                .collect()
        } else {
            numbered_blocks(text)
                .into_iter()
                .map(|b| {
                    let full = text
                        .lines()
                        .skip(b.first_line - 1)
                        .take(b.last_line + 1 - b.first_line)
                        .collect::<Vec<_>>()
                        .join("\n");
                    (b.number, (b.first_line, b.last_line, full))
                })
                .collect()
        };
    let mut missing = Vec::new();
    let questions = numbers
        .iter()
        .map(|n| {
            let (lines, text) = match blocks.get(n) {
                Some((a, b, text)) => ([*a, *b], text.clone()),
                None => {
                    missing.push(*n);
                    ([0, 0], String::new())
                }
            };
            Question {
                id: format!("{variant}-{n}"),
                rank: *n,
                text,
                source: QuestionSource {
                    file: format!("raw/{variant}.md"),
                    lines,
                },
                shown_at: None,
                answered_at: None,
            }
        })
        .collect();
    (questions, missing)
}

fn raw(dir: &Path, rel: &str, bytes: &[u8], files: &mut BTreeMap<String, String>) -> Result<()> {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    files.insert(rel.to_string(), write_raw(&path, bytes)?);
    Ok(())
}

pub fn import(layout: &Layout, args: ImportArgs) -> Result<ImportSummary> {
    validate_id(args.id, "task id")?;
    let frozen = freeze::load(layout)?;
    let order = parse_order(args.order)?;
    let from = args
        .from
        .canonicalize()
        .with_context(|| format!("{} does not exist", args.from.display()))?;
    let task_path = match args.task {
        Some(path) => path.to_path_buf(),
        None => from.join("task.md"),
    };
    let mut missing: Vec<String> = REQUIRED
        .iter()
        .filter(|n| !from.join(n).is_file())
        .map(|n| n.to_string())
        .collect();
    if !task_path.is_file() {
        missing.push(task_path.display().to_string());
    }
    if !missing.is_empty() {
        bail!(
            "cannot import from {}: missing {}",
            from.display(),
            missing.join(", ")
        );
    }
    let read = |name: &str| -> Result<Vec<u8>> {
        fs::read(from.join(name)).with_context(|| format!("cannot read {name}"))
    };
    let task_text = fs::read(&task_path)?;
    if String::from_utf8_lossy(&task_text).trim().is_empty() {
        bail!("the task text {} is empty", task_path.display());
    }
    let reference_text = read("my-list.md")?;
    if String::from_utf8_lossy(&reference_text).trim().is_empty() {
        bail!("my-list.md is empty; the reference list is required");
    }
    reference::parse(&String::from_utf8_lossy(&reference_text))
        .context("my-list.md cannot be read as a reference list")?;

    let blind_raw = read("blind.md")?;
    let blind_blocks = numbered_blocks(&String::from_utf8_lossy(&blind_raw));
    let total = blind_blocks.len();
    if total == 0
        || blind_blocks
            .iter()
            .enumerate()
            .any(|(i, b)| b.number != i + 1)
    {
        bail!("blind.md does not hold blind questions numbered 1 to n");
    }
    if let Some(empty) = blind_blocks.iter().find(|b| b.body.is_empty()) {
        bail!("blind question {} in blind.md is empty", empty.number);
    }

    let key_raw = read("key.json")?;
    let key_value: Value =
        serde_json::from_slice(&key_raw).context("key.json is not valid JSON")?;
    let key = parse_key(&key_value)?;
    let mut notes = Vec::new();
    let numbers: Vec<usize> = key.keys().copied().collect();
    if numbers != (1..=total).collect::<Vec<_>>() {
        bail!("key.json maps blind questions {numbers:?}, but blind.md holds 1 to {total}");
    }
    // A source question may repeat only under one blind question (grill 1
    // and its interactive repeat). The key keeps every occurrence, so the
    // report's source question count includes the repeat; "asked" counts
    // blind questions and is unaffected (DECISIONS.md, decision 24).
    let mut seen = BTreeMap::new();
    let mut by_variant: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    let mut source_count = 0;
    for (number, sources) in &key {
        if sources.is_empty() {
            bail!("key.json gives blind question {number} no source question");
        }
        let mut repeated: BTreeMap<(&str, usize), usize> = BTreeMap::new();
        for (variant, n) in sources {
            if *seen.entry((*variant, *n)).or_insert(*number) != *number {
                bail!("key.json lists source question {variant}-{n} more than once");
            }
            if !by_variant.entry(variant).or_default().insert(*n) {
                *repeated.entry((*variant, *n)).or_insert(1) += 1;
            }
            source_count += 1;
        }
        for ((variant, n), times) in repeated {
            notes.push(format!(
                "key.json lists source question {variant}-{n} {times} times under blind question {number}; each occurrence counts as a source question"
            ));
        }
    }

    let marks_raw = read("marks.md")?;
    let marks = parse_marks(&String::from_utf8_lossy(&marks_raw))?;
    let unmarked: Vec<String> = (1..=total)
        .filter(|n| !marks.contains_key(n))
        .map(|n| n.to_string())
        .collect();
    if !unmarked.is_empty() {
        bail!(
            "marks.md has no `important` or `not important` mark for question(s) {}",
            unmarked.join(", ")
        );
    }
    if let Some(extra) = marks.keys().find(|n| **n == 0 || **n > total) {
        bail!("marks.md marks question {extra}, but blind.md holds 1 to {total}");
    }
    let stripped: Vec<(String, Option<bool>)> = blind_blocks
        .iter()
        .map(|b| strip_inline_mark(&b.body))
        .collect();
    let bodies: Vec<String> = if stripped
        .iter()
        .all(|(body, mark)| mark.is_some() && !body.is_empty())
    {
        for (block, (_, inline)) in blind_blocks.iter().zip(&stripped) {
            if *inline != Some(marks[&block.number]) {
                bail!(
                    "blind.md carries a mark for question {} that differs from marks.md",
                    block.number
                );
            }
        }
        notes.push(
            "blind.md carries the marks inline; they agree with marks.md and are left out of the derived blind view".to_string(),
        );
        stripped.into_iter().map(|(body, _)| body).collect()
    } else {
        blind_blocks.iter().map(|b| b.body.clone()).collect()
    };

    let (repo, base) = match args.repo {
        Some(path) => {
            let repo = PathBuf::from(worktree::repo_toplevel(path)?).canonicalize()?;
            layout.refuse_root_inside(&repo, "target repository")?;
            let base = match args.base {
                Some(rev) => Some(worktree::resolve_commit(&repo, rev)?),
                None => None,
            };
            (Some(repo), base)
        }
        None => (
            None,
            args.base
                .filter(|rev| rev.len() == 40 && rev.chars().all(|c| c.is_ascii_hexdigit()))
                .map(str::to_lowercase),
        ),
    };

    let dir = layout.task_dir(args.id);
    if dir.exists() {
        bail!("task {} already exists at {}", args.id, dir.display());
    }
    let index = task::next_index(layout)?;
    fs::create_dir_all(dir.join("public"))?;
    fs::create_dir_all(dir.join("sealed"))?;
    fs::create_dir_all(dir.join("runs"))?;

    let mut files = BTreeMap::new();
    let mut origin = BTreeMap::new();
    raw(&dir, TASK_TEXT, &task_text, &mut files)?;
    origin.insert(
        task_path
            .file_name()
            .map_or("task.md".to_string(), |n| n.to_string_lossy().to_string()),
        TASK_TEXT.to_string(),
    );
    raw(&dir, REFERENCE, &reference_text, &mut files)?;
    origin.insert("my-list.md".to_string(), REFERENCE.to_string());
    for (name, rel) in [
        ("blind.md", "public/import/blind.md"),
        ("marks.md", "public/import/marks.md"),
        ("key.json", "sealed/import/key.json"),
    ] {
        raw(&dir, rel, &read(name)?, &mut files)?;
        origin.insert(name.to_string(), rel.to_string());
    }
    for name in OPTIONAL {
        if from.join(name).is_file() {
            let rel = format!("sealed/import/{name}");
            raw(&dir, &rel, &read(name)?, &mut files)?;
            origin.insert(name.to_string(), rel);
        }
    }

    let planned = task::order_for(index);
    if planned != order {
        notes.push(format!(
            "the hand run used the order {}, while the order table gives {} for index {index}",
            order.join(" "),
            planned.join(" ")
        ));
    }
    let mut runs = BTreeMap::new();
    for variant in VARIANTS {
        let rel_dir = task::attempt_dir(variant, 1);
        let name = format!("{variant}.md");
        let bytes = read(&name)?;
        raw(&dir, &format!("{rel_dir}/raw/{name}"), &bytes, &mut files)?;
        origin.insert(name.clone(), format!("{rel_dir}/raw/{name}"));
        if *variant == "rsdd" {
            raw(
                &dir,
                &format!("{rel_dir}/raw/{DIFF_FILE}"),
                &read(DIFF_FILE)?,
                &mut files,
            )?;
            origin.insert(DIFF_FILE.to_string(), format!("{rel_dir}/raw/{DIFF_FILE}"));
        }
        seal_dir(&dir.join(&rel_dir).join("raw"))?;
        let numbers = by_variant.get(variant).cloned().unwrap_or_default();
        let (questions, unlocated) =
            variant_questions(variant, &String::from_utf8_lossy(&bytes), &numbers);
        if !unlocated.is_empty() {
            notes.push(format!(
                "source question(s) {} of {variant} were not located in {name}; their text is left empty",
                unlocated
                    .iter()
                    .map(|n| format!("{variant}-{n}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        write_json(
            &dir.join(&rel_dir).join(QUESTIONS),
            &QuestionsFile {
                schema: 1,
                task: args.id.to_string(),
                variant: variant.to_string(),
                run: rel_dir.clone(),
                agent: args.agent.map(str::to_string),
                agent_version: None,
                model: args.model.map(str::to_string),
                effort: None,
                sessions: Vec::new(),
                extraction: None,
                questions,
            },
        )?;
        let position = order
            .iter()
            .position(|o| o == variant)
            .expect("validated order")
            + 1;
        runs.insert(
            variant.to_string(),
            VariantRuns {
                attempts: vec![RunRecord {
                    attempt: 1,
                    dir: rel_dir,
                    state: RunState::Done,
                    position,
                    out_of_order: false,
                    started_at: None,
                    ended_at: None,
                }],
            },
        );
    }

    let mut blind = format!(
        "# Blind questions, task {}\n\nImported from a hand-run task; the original is `public/import/blind.md`.\n",
        args.id
    );
    let mut marks_text = format!(
        "# Marks, task {}\n\nrater.kind: {RATER_KIND}\n\nImported from a hand-run task; the original is `public/import/marks.md`.\n\n",
        args.id
    );
    let mut important = 0;
    for (block, body) in blind_blocks.iter().zip(&bodies) {
        blind.push_str(&format!("\n## {}\n\n{}\n", block.number, body));
        let value = if marks[&block.number] {
            important += 1;
            IMPORTANT
        } else {
            NOT_IMPORTANT
        };
        marks_text.push_str(&format!("{}: {value}\n", block.number));
    }
    let key_file = KeyFile {
        schema: 1,
        task: args.id.to_string(),
        questions: key
            .iter()
            .map(|(number, sources)| KeyEntry {
                number: *number,
                sources: sources.iter().map(|(v, n)| format!("{v}-{n}")).collect(),
            })
            .collect(),
    };
    let mut key_bytes = serde_json::to_vec_pretty(&key_file)?;
    key_bytes.push(b'\n');
    raw(&dir, BLIND, blind.as_bytes(), &mut files)?;
    raw(&dir, KEY, &key_bytes, &mut files)?;
    raw(&dir, MARKS, marks_text.as_bytes(), &mut files)?;

    let imported_at = now();
    let manifest = Manifest {
        schema: 1,
        id: args.id.to_string(),
        index,
        created_at: imported_at.clone(),
        source: Source {
            kind: KIND.to_string(),
            repo,
            base,
            base_rev: args.base.map(str::to_string),
        },
        tool: ToolInfo {
            version: TOOL_VERSION.to_string(),
            rsdd_commit: frozen.rsdd_commit.clone(),
        },
        // An imported task takes the table slot for its index; the order it
        // really ran in is only noted (DECISIONS.md, decision 20).
        variant_order: planned,
        actual_order: order.clone(),
        runs,
        llm: BTreeMap::new(),
        blind: Some(BlindRecord {
            published_at: imported_at.clone(),
            questions: total,
            groups_from: KIND.to_string(),
        }),
        marking: Some(MarkingRecord {
            last_answer_at: None,
            no_wait: false,
            sessions: Vec::new(),
            lock: Some(MarkLock {
                locked_at: imported_at.clone(),
                sha256: files[MARKS].clone(),
                rater_kind: RATER_KIND.to_string(),
                questions: total,
                important,
                not_important: total - important,
                no_wait: false,
            }),
        }),
        report: None,
        import: Some(ImportRecord {
            imported_at,
            from,
            order,
            model: args.model.map(str::to_string),
            agent: args.agent.map(str::to_string),
            files: origin,
            notes: notes.clone(),
        }),
        cleaned: None,
        files,
    };
    manifest.save(layout)?;
    Ok(ImportSummary {
        index,
        blind: total,
        sources: source_count,
        important,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn source_ids_in_many_spellings_are_read() {
        assert_eq!(parse_source("grill-3"), Some(("grill", 3)));
        assert_eq!(parse_source("G3"), Some(("grill", 3)));
        assert_eq!(parse_source("grill-me 2"), Some(("grill", 2)));
        assert_eq!(parse_source("K1"), Some(("control", 1)));
        assert_eq!(parse_source("RSDD_4"), Some(("rsdd", 4)));
        assert_eq!(parse_source("x4"), None);
        assert_eq!(parse_source("rsdd-4a"), None);
    }

    #[test]
    fn keys_in_several_shapes_give_the_same_mapping() {
        let expected: BTreeMap<usize, Vec<(&str, usize)>> = [
            (1, vec![("control", 2), ("rsdd", 1)]),
            (2, vec![("grill", 1)]),
        ]
        .into_iter()
        .collect();
        let shapes = [
            json!({"1": ["control-2", "rsdd-1"], "2": "grill-1"}),
            json!({"key": {"1": [{"variant": "K", "question": 2}, {"variant": "rsdd", "n": 1}], "2": ["G1"]}}),
            json!([{"number": 1, "sources": ["K2", "R1"]}, {"blind": 2, "source": "grill-1"}]),
            json!({"questions": [{"number": 1, "sources": ["control-2", "rsdd-1"]}, {"number": 2, "sources": ["grill-1"]}]}),
            json!({"control-2": 1, "rsdd-1": 1, "grill-1": 2}),
            json!({"1": {"control": [2], "rsdd": 1}, "2": {"grill": [1]}}),
        ];
        for shape in shapes {
            let mut key = parse_key(&shape).unwrap();
            for sources in key.values_mut() {
                sources.sort();
            }
            assert_eq!(key, expected, "{shape}");
        }
        assert!(parse_key(&json!({"1": ["other-1"]})).is_err());
    }

    #[test]
    fn numbered_blocks_come_from_headings_or_lists() {
        let headings = "# Blind\n\nIntro.\n\n## 1\n\n**Decision:** a\n**Risk:** r\n\n## Question 2. Title\n\nbody\n\n## Notes\nignored\n";
        let blocks = numbered_blocks(headings);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].body, "**Decision:** a\n**Risk:** r");
        assert_eq!(blocks[1].body, "Title\n\nbody");
        assert_eq!((blocks[1].first_line, blocks[1].last_line), (10, 12));
        let list = "Questions:\n\n1. **Decision:** a\n   **Risk:** r\n2) **Decision:** b\n   **Risk:** s\n";
        let blocks = numbered_blocks(list);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].body, "**Decision:** a\n**Risk:** r");
        assert_eq!(blocks[1].number, 2);
    }

    #[test]
    fn marks_in_lists_and_tables_are_read() {
        let text = "# Marks, task 1\n\nrater.kind: human\n\n1: important\n- 2. Not important\n| 3 | unimportant |\n4 — important (sightings)\n5:\n";
        let marks = parse_marks(text).unwrap();
        assert_eq!(
            marks,
            [(1, true), (2, false), (3, false), (4, true)]
                .into_iter()
                .collect()
        );
        assert!(parse_marks("1: important\n1: not important\n").is_err());
    }

    #[test]
    fn unclear_mark_lines_are_refused_and_named() {
        for line in [
            "2. not very important",
            "2. не очень важно",
            "2. very important",
            "2. important, not unimportant",
            "2 | important | unimportant |",
            "2. important, but not really",
            "2. не не важно",
        ] {
            let err = parse_marks(&format!("1. important\n{line}\n"))
                .unwrap_err()
                .to_string();
            assert!(err.contains("line 2 is unclear"), "{line}: {err}");
            assert!(err.contains(line), "{line}: {err}");
        }
        let marks = parse_marks("1. important; important\n2: не важно\n").unwrap();
        assert_eq!(marks, [(1, true), (2, false)].into_iter().collect());
    }

    #[test]
    fn key_sources_can_name_the_source_file_and_carry_an_occurrence_label() {
        let key = parse_key(&json!({
            "1": [{"source": "control.md", "question": 2}, {"source": "rsdd.md", "question": 1}],
            "2": [{"source": "grill.md", "question": 1}, {"source": "grill.md", "question": 1, "variant": "live repeat"}]
        }))
        .unwrap();
        assert_eq!(key[&1], vec![("control", 2), ("rsdd", 1)]);
        assert_eq!(key[&2], vec![("grill", 1), ("grill", 1)]);
        assert!(parse_key(&json!({"1": [{"source": "other.md", "question": 1}]})).is_err());
        assert!(parse_key(&json!({"1": [{"source": "grill.md"}]})).is_err());
    }

    #[test]
    fn marks_in_russian_are_read() {
        let text = "1. Важный\n2. Неважный\n3: не важно\n4 - важно\n";
        let marks = parse_marks(text).unwrap();
        assert_eq!(
            marks,
            [(1, true), (2, false), (3, false), (4, true)]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn a_mark_at_the_end_of_a_blind_question_is_split_off() {
        assert_eq!(
            strip_inline_mark("**Decision:** a\n**Risk:** r. Неважный"),
            ("**Decision:** a\n**Risk:** r.".to_string(), Some(false))
        );
        assert_eq!(
            strip_inline_mark("**Decision:** a\n**Risk:** r. Not important\n"),
            ("**Decision:** a\n**Risk:** r.".to_string(), Some(false))
        );
        assert_eq!(
            strip_inline_mark("**Decision:** a\n**Risk:** r. Important"),
            ("**Decision:** a\n**Risk:** r.".to_string(), Some(true))
        );
        assert_eq!(
            strip_inline_mark("**Decision:** a\n**Risk:** r."),
            ("**Decision:** a\n**Risk:** r.".to_string(), None)
        );
        assert_eq!(
            strip_inline_mark("Important"),
            ("Important".to_string(), None)
        );
    }

    #[test]
    fn the_order_must_name_each_variant_once() {
        assert_eq!(parse_order("G,R,K").unwrap(), ["grill", "rsdd", "control"]);
        assert_eq!(parse_order("rsdd, control, grill").unwrap()[2], "grill");
        assert!(parse_order("G,G,K").is_err());
        assert!(parse_order("G,R").is_err());
    }
}
