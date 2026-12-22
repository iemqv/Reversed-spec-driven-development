use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent::{self, Turn};
use crate::config::{Config, Layout};
use crate::freeze::{self, Freeze};
use crate::llm::{self, LlmState, StepRequest};
use crate::sections::decision_section;
use crate::task::{self, Manifest, QUESTIONS, RunState, TRANSCRIPT};
use crate::util::{read_json, write_json};
use crate::variant::{
    RUN_FILE, RunFile, SessionRecord, brief_body, control, grill, open_agent, path_text, render,
    rsdd,
};

pub const EXTRACT_STEP: &str = "extract-grill";
pub const EXTRACT_PROMPT: &str = "eval/prompts/extract-grill.md";
const TURNS_FILE: &str = "turns.json";

pub struct CollectOptions<'a> {
    pub task: &'a str,
    pub variant: &'a str,
    pub agent: Option<&'a str>,
    pub rerun: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionsFile {
    pub schema: u32,
    pub task: String,
    pub variant: String,
    pub run: String,
    pub agent: Option<String>,
    pub agent_version: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sessions: Vec<SessionRef>,
    pub extraction: Option<Extraction>,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRef {
    pub role: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Extraction {
    pub step: String,
    pub attempt: u32,
    pub dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub rank: usize,
    pub text: String,
    pub source: Source,
    pub shown_at: Option<String>,
    pub answered_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub file: String,
    pub lines: [usize; 2],
}

#[derive(Debug, Clone, Serialize)]
struct TranscriptLine<'a> {
    session: &'a str,
    turn: usize,
    role: &'a str,
    text: &'a str,
    timestamp: Option<&'a str>,
}

struct SessionTurns {
    role: String,
    turns: Vec<Turn>,
    first_line: usize,
}

pub fn collect(layout: &Layout, config: &Config, opts: CollectOptions) -> Result<QuestionsFile> {
    task::validate_variant(opts.variant)?;
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    crate::blind::ensure_collect_allowed(&manifest)?;
    let record = manifest
        .current_run(opts.variant)
        .cloned()
        .with_context(|| {
            format!(
                "variant {} of task {} has not run yet; run it before collecting",
                opts.variant, manifest.id
            )
        })?;
    if record.state != RunState::Done {
        bail!(
            "variant {} of task {} is {} (attempt {}); only a finished run can be collected",
            opts.variant,
            manifest.id,
            record.state.describe(),
            record.attempt
        );
    }
    if opts.rerun && opts.variant != grill::VARIANT {
        bail!("--rerun applies only to the grill variant, whose collection runs an LLM step");
    }
    let run_dir = layout.task_dir(&manifest.id).join(&record.dir);
    let run_file: RunFile = read_json(&run_dir.join(RUN_FILE))?;
    let raw_names: Vec<String> = run_file
        .raw_files
        .iter()
        .map(|f| format!("{}/raw/{}", record.dir, f.file))
        .collect();
    let raw_refs: Vec<&str> = raw_names.iter().map(String::as_str).collect();
    manifest.verify_files(layout, &raw_refs)?;

    let sessions = read_sessions(&run_dir, &run_file)?;
    write_transcript(&run_dir.join(TRANSCRIPT), &sessions)?;

    let (questions, extraction) = match opts.variant {
        control::VARIANT => (
            output_questions(&run_dir, &run_file, opts.variant, |s| {
                s.role == control::ROLE
            })?,
            None,
        ),
        rsdd::VARIANT => (
            output_questions(&run_dir, &run_file, opts.variant, |s| {
                s.role == rsdd::REVIEWER || s.role == rsdd::REVIEWER_RESUME
            })?,
            None,
        ),
        grill::VARIANT => {
            let (questions, extraction) = grill_questions(
                layout,
                config,
                &freeze,
                &mut manifest,
                &record.dir,
                &sessions,
                &opts,
            )?;
            (questions, Some(extraction))
        }
        other => bail!("unknown variant `{other}`"),
    };

    let file = QuestionsFile {
        schema: 1,
        task: manifest.id.clone(),
        variant: opts.variant.to_string(),
        run: record.dir.clone(),
        agent: Some(run_file.agent.name.clone()),
        agent_version: Some(run_file.agent.version.clone()),
        model: Some(run_file.model.clone()),
        effort: run_file.effort.clone(),
        sessions: run_file
            .sessions
            .iter()
            .map(|s| SessionRef {
                role: s.role.clone(),
                id: s.id.clone(),
            })
            .collect(),
        extraction,
        questions,
    };
    write_json(&run_dir.join(QUESTIONS), &file)?;
    Ok(file)
}

fn read_sessions(run_dir: &Path, run_file: &RunFile) -> Result<Vec<SessionTurns>> {
    let mut sessions = Vec::new();
    let mut line = 1;
    for session in &run_file.sessions {
        let Some(transcript) = &session.transcript else {
            continue;
        };
        let path = run_dir.join("raw").join(&transcript.file);
        let bytes = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let turns = agent::transcript_turns(&run_file.agent.name, &bytes)?;
        let count = turns.len();
        sessions.push(SessionTurns {
            role: session.role.clone(),
            turns,
            first_line: line,
        });
        line += count;
    }
    Ok(sessions)
}

fn write_transcript(path: &Path, sessions: &[SessionTurns]) -> Result<()> {
    let mut text = String::new();
    for session in sessions {
        for (index, turn) in session.turns.iter().enumerate() {
            let line = TranscriptLine {
                session: &session.role,
                turn: index + 1,
                role: &turn.role,
                text: &turn.text,
                timestamp: turn.timestamp.as_deref(),
            };
            text.push_str(&serde_json::to_string(&line)?);
            text.push('\n');
        }
    }
    fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}

fn output_questions(
    run_dir: &Path,
    run_file: &RunFile,
    variant: &str,
    pick: impl Fn(&SessionRecord) -> bool,
) -> Result<Vec<Question>> {
    let session = run_file
        .sessions
        .iter()
        .rev()
        .find(|s| pick(s) && !s.is_error)
        .context("the run has no successful session whose output holds the questions")?;
    let rel = format!("raw/{}", session.output.file);
    let text =
        fs::read_to_string(run_dir.join(&rel)).with_context(|| format!("cannot read {rel}"))?;
    // Unreadable output does not fail the run: it stays done and collect keeps
    // refusing until someone fixes it by hand (DECISIONS.md, step 3, decision 13).
    // Every question is taken, even past the limit of five (decision 14).
    let section = decision_section(&text);
    if !section.found {
        bail!("{rel} has no `## Decisions to confirm` section; its questions cannot be collected");
    }
    if section.blocks.is_empty() && !section.says_no_decisions() {
        bail!(
            "{rel} has no numbered questions and does not say that no important decisions were found"
        );
    }
    Ok(section
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| Question {
            id: format!("{variant}-{}", index + 1),
            rank: index + 1,
            text: block.text.clone(),
            source: Source {
                file: rel.clone(),
                lines: [block.first_line, block.last_line],
            },
            shown_at: None,
            answered_at: None,
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
struct Candidate<'a> {
    turn: usize,
    text: &'a str,
}

#[derive(Debug, Clone)]
struct Extracted {
    turn: usize,
    offset: usize,
    text: String,
}

fn grill_questions(
    layout: &Layout,
    config: &Config,
    freeze: &Freeze,
    manifest: &mut Manifest,
    run_rel: &str,
    sessions: &[SessionTurns],
    opts: &CollectOptions,
) -> Result<(Vec<Question>, Extraction)> {
    let session = sessions
        .iter()
        .find(|s| s.role == grill::ROLE)
        .context("the grill run has no transcript; its questions cannot be collected")?;
    let turns = &session.turns;
    let candidates: Vec<Candidate> = turns
        .iter()
        .enumerate()
        .filter(|(index, turn)| {
            turn.role == "assistant" && turns.get(index + 1).is_some_and(|next| next.role == "user")
        })
        .map(|(index, turn)| Candidate {
            turn: index + 1,
            text: &turn.text,
        })
        .collect();

    let previous = llm::latest(manifest, EXTRACT_STEP, run_rel).cloned();
    let reuse = match &previous {
        Some(attempt) if attempt.state == LlmState::Done && !opts.rerun => Some(attempt.clone()),
        Some(attempt) if !opts.rerun => bail!(
            "the last {EXTRACT_STEP} attempt ({}) was {}: {}; pass --rerun to run the step again as a new attempt",
            attempt.dir,
            attempt.state.describe(),
            attempt.error.as_deref().unwrap_or("no reason recorded")
        ),
        _ => None,
    };

    let (attempt, extracted) = match reuse {
        Some(attempt) => {
            let output = format!("{}/{}", attempt.dir, llm::OUTPUT_FILE);
            manifest.verify_files(layout, &[&output])?;
            let text = fs::read_to_string(layout.task_dir(&manifest.id).join(&output))
                .with_context(|| format!("cannot read {output}"))?;
            let extracted = validate_extraction(&text, &candidates).map_err(|e| {
                anyhow::anyhow!("the stored {EXTRACT_STEP} output {output} is not valid: {e}")
            })?;
            (attempt, extracted)
        }
        None => {
            if candidates.is_empty() {
                bail!(
                    "the grill transcript has no assistant turn that the human answered; there is nothing to extract"
                );
            }
            let agent = open_agent(config, freeze, opts.agent)?;
            let template = freeze.read_frozen(EXTRACT_PROMPT)?;
            let turns_json = serde_json::to_vec_pretty(&candidates)?;
            let (attempt, result) = llm::run_step(
                layout,
                freeze,
                &agent,
                manifest,
                StepRequest {
                    step: EXTRACT_STEP,
                    input: run_rel,
                    staged: vec![(TURNS_FILE.to_string(), turns_json)],
                    workdir: None,
                    own_worktree: None,
                },
                |inputs| {
                    render(
                        brief_body(&template),
                        &[("TURNS_FILE", &path_text(&inputs.join(TURNS_FILE)))],
                    )
                },
                |output| validate_extraction(output, &candidates),
            )?;
            match result {
                Ok(extracted) => (attempt, extracted),
                Err(reason) => bail!(
                    "the {EXTRACT_STEP} attempt {} was {}: {reason}; pass --rerun to try again",
                    attempt.dir,
                    attempt.state.describe()
                ),
            }
        }
    };

    let questions = extracted
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let line = session.first_line + item.turn - 1;
            Question {
                id: format!("{}-{}", grill::VARIANT, index + 1),
                rank: index + 1,
                text: item.text,
                source: Source {
                    file: TRANSCRIPT.to_string(),
                    lines: [line, line],
                },
                shown_at: turns[item.turn - 1].timestamp.clone(),
                answered_at: turns.get(item.turn).and_then(|t| t.timestamp.clone()),
            }
        })
        .collect();
    Ok((
        questions,
        Extraction {
            step: EXTRACT_STEP.to_string(),
            attempt: attempt.attempt,
            dir: attempt.dir,
        },
    ))
}

pub fn json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then(|| &text[start..=end])
}

fn validate_extraction(
    output: &str,
    candidates: &[Candidate],
) -> std::result::Result<Vec<Extracted>, String> {
    let body = json_object(output).ok_or("the output contains no JSON object")?;
    let value: Value =
        serde_json::from_str(body).map_err(|e| format!("the output is not valid JSON: {e}"))?;
    let items = value
        .get("questions")
        .and_then(Value::as_array)
        .ok_or("the JSON has no `questions` array")?;
    let allowed: BTreeMap<usize, &str> = candidates.iter().map(|c| (c.turn, c.text)).collect();
    let mut extracted = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let number = index + 1;
        let turn = item
            .get("turn")
            .and_then(Value::as_u64)
            .ok_or(format!("question {number} has no numeric `turn`"))? as usize;
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .ok_or(format!("question {number} has no `text`"))?;
        let source = allowed.get(&turn).ok_or(format!(
            "question {number} cites turn {turn}, which is not an answered assistant turn"
        ))?;
        if text.trim().is_empty() {
            return Err(format!("question {number} is empty"));
        }
        let offset = source.find(text).ok_or(format!(
            "question {number} is not a verbatim substring of turn {turn}"
        ))?;
        extracted.push(Extracted {
            turn,
            offset,
            text: text.to_string(),
        });
    }
    extracted.sort_by_key(|item| (item.turn, item.offset));
    Ok(extracted)
}
