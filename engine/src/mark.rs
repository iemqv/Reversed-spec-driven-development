use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, Write};
use std::os::unix::fs::PermissionsExt;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::blind::{BLIND, MARKS};
use crate::collect::QuestionsFile;
use crate::config::Layout;
use crate::task::{Manifest, QUESTIONS, VARIANTS};
use crate::util::{now, read_json, sha256_file};
use crate::variant::{RUN_FILE, RunFile};

pub const WAIT_HOURS: i64 = 24;
pub const IMPORTANT: &str = "important";
pub const NOT_IMPORTANT: &str = "not important";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MarkingRecord {
    pub last_answer_at: Option<String>,
    pub no_wait: bool,
    pub sessions: Vec<MarkSession>,
    pub lock: Option<MarkLock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkSession {
    pub started_at: String,
    pub ended_at: String,
    pub marked: usize,
    pub no_wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarkLock {
    pub locked_at: String,
    pub sha256: String,
    pub rater_kind: String,
    pub questions: usize,
    pub important: usize,
    pub not_important: usize,
    pub no_wait: bool,
}

pub struct MarkOptions<'a> {
    pub task: &'a str,
    pub no_wait: bool,
}

pub struct MarkSummary {
    pub total: usize,
    pub marked_now: usize,
    pub marked: usize,
}

pub struct BlindQuestion {
    pub number: usize,
    pub body: String,
}

pub struct MarksFile {
    pub lines: Vec<String>,
    pub rater_kind: Option<String>,
    pub marks: BTreeMap<usize, Vec<String>>,
}

impl MarksFile {
    pub fn parse(text: &str) -> MarksFile {
        let mut rater_kind = None;
        let mut marks: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("rater.kind:") {
                rater_kind = Some(rest.trim().to_string()).filter(|k| !k.is_empty());
                continue;
            }
            if let Some((number, value)) = mark_line(trimmed) {
                marks.entry(number).or_default().push(value);
            }
        }
        MarksFile {
            lines: text.lines().map(str::to_string).collect(),
            rater_kind,
            marks,
        }
    }

    pub fn valid_mark(&self, number: usize) -> Option<&str> {
        match self.marks.get(&number).map(Vec::as_slice) {
            Some([value]) => normalize_mark(value),
            _ => None,
        }
    }

    pub fn set(&mut self, number: usize, value: &str) {
        let line = format!("{number}: {value}");
        match self
            .lines
            .iter()
            .position(|l| mark_line(l.trim()).is_some_and(|(n, _)| n == number))
        {
            Some(index) => self.lines[index] = line,
            None => self.lines.push(line),
        }
        self.marks.insert(number, vec![value.to_string()]);
    }

    pub fn text(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }
}

fn mark_line(line: &str) -> Option<(usize, String)> {
    let (number, value) = line.split_once(':')?;
    let number = number.trim().parse().ok()?;
    Some((number, value.trim().to_string()))
}

pub fn normalize_mark(value: &str) -> Option<&'static str> {
    let lowered = value.trim().to_lowercase();
    let words: Vec<&str> = lowered.split_whitespace().collect();
    match words.as_slice() {
        ["important"] => Some(IMPORTANT),
        ["not", "important"] => Some(NOT_IMPORTANT),
        _ => None,
    }
}

pub fn parse_blind(text: &str) -> Vec<BlindQuestion> {
    let mut questions: Vec<BlindQuestion> = Vec::new();
    let mut current: Option<(usize, Vec<&str>)> = None;
    let close = |current: &mut Option<(usize, Vec<&str>)>, questions: &mut Vec<BlindQuestion>| {
        if let Some((number, lines)) = current.take() {
            questions.push(BlindQuestion {
                number,
                body: lines.join("\n").trim().to_string(),
            });
        }
    };
    for line in text.lines() {
        if let Some(number) = line
            .strip_prefix("## ")
            .and_then(|rest| rest.trim().parse::<usize>().ok())
        {
            close(&mut current, &mut questions);
            current = Some((number, Vec::new()));
            continue;
        }
        if let Some((_, lines)) = current.as_mut() {
            lines.push(line);
        }
    }
    close(&mut current, &mut questions);
    questions
}

fn parse_time(text: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(text, &Rfc3339).ok()
}

pub fn last_answer(layout: &Layout, manifest: &Manifest) -> Result<Option<String>> {
    let mut latest: Option<(OffsetDateTime, String)> = None;
    let mut consider = |text: &str| {
        if let Some(at) = parse_time(text)
            && latest.as_ref().is_none_or(|(best, _)| at > *best)
        {
            latest = Some((at, text.to_string()));
        }
    };
    for variant in VARIANTS {
        let Some(record) = manifest.current_run(variant) else {
            continue;
        };
        let run_dir = layout.task_dir(&manifest.id).join(&record.dir);
        let questions = run_dir.join(QUESTIONS);
        if questions.is_file() {
            let file: QuestionsFile = read_json(&questions)?;
            for question in &file.questions {
                if let Some(at) = &question.answered_at {
                    consider(at);
                }
            }
        }
        let run_path = run_dir.join(RUN_FILE);
        if run_path.is_file() {
            let run: RunFile = read_json(&run_path)?;
            for session in run.sessions.iter().filter(|s| s.mode == "interactive") {
                consider(&session.ended_at);
            }
        }
    }
    Ok(latest.map(|(_, text)| text))
}

fn check_wait(layout: &Layout, manifest: &mut Manifest, no_wait: bool) -> Result<bool> {
    let last = last_answer(layout, manifest)?;
    let marking = manifest.marking.get_or_insert_with(MarkingRecord::default);
    marking.last_answer_at = last.clone();
    let Some(last) = last else {
        return Ok(false);
    };
    let opens = parse_time(&last).expect("parsed before") + time::Duration::hours(WAIT_HOURS);
    if OffsetDateTime::now_utc() >= opens {
        return Ok(false);
    }
    if no_wait || marking.no_wait {
        marking.no_wait = true;
        return Ok(true);
    }
    bail!(
        "marking opens {WAIT_HOURS} hours after the last recorded answer ({last}), at {}; pass --no-wait to mark earlier (it is recorded and reported)",
        opens.format(&Rfc3339).unwrap_or_default()
    );
}

fn load_published(layout: &Layout, task: &str) -> Result<(Manifest, Vec<BlindQuestion>)> {
    let manifest = Manifest::load(layout, task)?;
    if manifest.blind.is_none() {
        bail!(
            "the blind questions of task {} are not published; run `rsdd-eval blind publish {}` first",
            manifest.id,
            manifest.id
        );
    }
    if manifest.marking.as_ref().is_some_and(|m| m.lock.is_some()) {
        bail!("the marks of task {} are locked", manifest.id);
    }
    manifest.verify_files(layout, &[BLIND])?;
    let text = fs::read_to_string(layout.task_dir(&manifest.id).join(BLIND))?;
    let questions = parse_blind(&text);
    let expected = manifest.blind.as_ref().map_or(0, |b| b.questions);
    if questions.len() != expected || questions.iter().enumerate().any(|(i, q)| q.number != i + 1) {
        bail!("{BLIND} does not hold questions 1 to {expected}");
    }
    Ok((manifest, questions))
}

fn read_marks(layout: &Layout, manifest: &Manifest) -> Result<MarksFile> {
    let path = layout.task_dir(&manifest.id).join(MARKS);
    let text =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(MarksFile::parse(&text))
}

pub fn mark(
    layout: &Layout,
    opts: MarkOptions,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> Result<MarkSummary> {
    let (mut manifest, questions) = load_published(layout, opts.task)?;
    let no_wait = check_wait(layout, &mut manifest, opts.no_wait)?;
    manifest.save(layout)?;
    let path = layout.task_dir(&manifest.id).join(MARKS);
    let mut marks = read_marks(layout, &manifest)?;
    let pending: Vec<&BlindQuestion> = questions
        .iter()
        .filter(|q| marks.valid_mark(q.number).is_none())
        .collect();
    let started_at = now();
    let total = questions.len();
    let mut marked_now = 0;
    for (index, question) in pending.iter().enumerate() {
        let value = loop {
            write!(
                output,
                "\nQuestion {} ({} of {} left to mark)\n\n{}\n\nImportant? [i] important, [n] not important, [q] stop: ",
                question.number,
                index + 1,
                pending.len(),
                question.body
            )?;
            output.flush()?;
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                break None;
            }
            match line.trim().to_lowercase().as_str() {
                "i" | "important" => break Some(IMPORTANT),
                "n" | "not important" => break Some(NOT_IMPORTANT),
                "q" | "quit" => break None,
                _ => writeln!(output, "Answer i, n or q.")?,
            }
        };
        let Some(value) = value else {
            writeln!(output)?;
            break;
        };
        marks.set(question.number, value);
        fs::write(&path, marks.text())
            .with_context(|| format!("cannot write {}", path.display()))?;
        marked_now += 1;
    }
    let marked = questions
        .iter()
        .filter(|q| marks.valid_mark(q.number).is_some())
        .count();
    if marked_now > 0 {
        manifest
            .marking
            .get_or_insert_with(MarkingRecord::default)
            .sessions
            .push(MarkSession {
                started_at,
                ended_at: now(),
                marked: marked_now,
                no_wait,
            });
        manifest.save(layout)?;
    }
    Ok(MarkSummary {
        total,
        marked_now,
        marked,
    })
}

pub fn lock(layout: &Layout, opts: MarkOptions) -> Result<MarkLock> {
    let (mut manifest, questions) = load_published(layout, opts.task)?;
    let marks = read_marks(layout, &manifest)?;
    let mut problems = Vec::new();
    if marks.rater_kind.is_none() {
        problems.push("the header line `rater.kind:` is missing or empty".to_string());
    }
    let mut important = 0;
    for question in &questions {
        match marks.marks.get(&question.number).map(Vec::as_slice) {
            None | Some([]) => problems.push(format!("question {} has no mark", question.number)),
            Some([value]) => match normalize_mark(value) {
                Some(IMPORTANT) => important += 1,
                Some(_) => {}
                None if value.is_empty() => {
                    problems.push(format!("question {} has no mark", question.number))
                }
                None => problems.push(format!(
                    "question {} has the mark `{value}`; write `{IMPORTANT}` or `{NOT_IMPORTANT}`",
                    question.number
                )),
            },
            Some(_) => problems.push(format!(
                "question {} has more than one mark line",
                question.number
            )),
        }
    }
    for number in marks.marks.keys() {
        if *number == 0 || *number > questions.len() {
            problems.push(format!("there is no blind question {number}"));
        }
    }
    if !problems.is_empty() {
        bail!("{MARKS} cannot be locked:\n  {}", problems.join("\n  "));
    }
    let no_wait = check_wait(layout, &mut manifest, opts.no_wait)?;
    let path = layout.task_dir(&manifest.id).join(MARKS);
    let sha256 = sha256_file(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444))?;
    let lock = MarkLock {
        locked_at: now(),
        sha256: sha256.clone(),
        rater_kind: marks.rater_kind.clone().unwrap_or_default(),
        questions: questions.len(),
        important,
        not_important: questions.len() - important,
        no_wait,
    };
    manifest.files.insert(MARKS.to_string(), sha256);
    manifest
        .marking
        .get_or_insert_with(MarkingRecord::default)
        .lock = Some(lock.clone());
    manifest.save(layout)?;
    Ok(lock)
}

pub fn progress(layout: &Layout, manifest: &Manifest) -> Option<(usize, usize)> {
    let total = manifest.blind.as_ref()?.questions;
    let marks = read_marks(layout, manifest).ok()?;
    let marked = (1..=total)
        .filter(|n| marks.valid_mark(*n).is_some())
        .count();
    Some((marked, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blind_questions_are_read_by_number() {
        let text = "# Blind\n\nIntro.\n\n## 1\n\n**Decision:** a\n\n## 2\n\n**Decision:** b\n**Risk:** r\n";
        let questions = parse_blind(text);
        assert_eq!(questions.len(), 2);
        assert_eq!(questions[0].number, 1);
        assert_eq!(questions[0].body, "**Decision:** a");
        assert_eq!(questions[1].body, "**Decision:** b\n**Risk:** r");
    }

    #[test]
    fn marks_are_parsed_and_updated_in_place() {
        let mut marks =
            MarksFile::parse("# Marks\n\nrater.kind: human\n\n1:\n2: Not  Important\n3: maybe\n");
        assert_eq!(marks.rater_kind.as_deref(), Some("human"));
        assert_eq!(marks.valid_mark(1), None);
        assert_eq!(marks.valid_mark(2), Some(NOT_IMPORTANT));
        assert_eq!(marks.valid_mark(3), None);
        marks.set(1, IMPORTANT);
        marks.set(4, NOT_IMPORTANT);
        assert_eq!(
            marks.text(),
            "# Marks\n\nrater.kind: human\n\n1: important\n2: Not  Important\n3: maybe\n4: not important\n"
        );
        assert_eq!(normalize_mark(" important "), Some(IMPORTANT));
        assert_eq!(normalize_mark("i"), None);
    }
}
