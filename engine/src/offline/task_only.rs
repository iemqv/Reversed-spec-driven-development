//! Task-only diagnostic (`rsdd-eval offline-task-only`).
//!
//! A fresh session gets the task text and nothing else, lists up to ten open
//! decisions, and the frozen matcher compares them with the reference list.
//! It shows what can be asked without the framing of a diff. Setup, runs and
//! matching work as in `rsdd-eval offline`, with one version, `task-only`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Env, MATCH_FILE, MATCH_TRIES, MatchResult, Setup, TASK_TEXT, Unit, checked_session,
    from_working_tree, keep_or_run, list, open, pair, run_dir, run_match, run_units, spread,
    staging, write_report,
};
use crate::analysis::MATCH_PROMPT;
use crate::reference::{self, Item};
use crate::score::Reading;
use crate::sections::{Block, decision_section};
use crate::util::{read_json, sha256_bytes, write_json};
use crate::variant::{brief_body, path_text, render};

pub const PROMPT: &str = "eval/prompts/open-decisions.md";
const VERSION: &str = "task-only";
const ROLE: &str = "open-decisions";
const DECISIONS_FILE: &str = "decisions.json";
const MAX_ENTRIES: usize = 10;
/// The reviewer may ask this many questions, so the report also counts what
/// the first entries alone raise.
const REVIEWER_LIMIT: usize = 5;

#[derive(clap::Args)]
pub struct Options {
    #[arg(
        long,
        help = "Directory with tasks/<id>/task.md; stored diffs are ignored"
    )]
    inputs: PathBuf,
    #[arg(
        long,
        help = "Directory with <id>.md reference lists; without it nothing is matched"
    )]
    reference: Option<PathBuf>,
    #[arg(long, help = "Output directory, outside the RSDD repository")]
    out: PathBuf,
    #[arg(
        long,
        help = "RSDD repository (default: the one this engine is built from)"
    )]
    rsdd_repo: Option<PathBuf>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Task ids (default: all in --inputs)"
    )]
    tasks: Vec<String>,
    #[arg(long, default_value_t = 3)]
    runs: u32,
    #[arg(long, default_value_t = 1, help = "Sessions run in parallel")]
    jobs: usize,
    #[arg(long, help = "Required for a new output directory")]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(long, default_value = "claude")]
    agent: String,
    #[arg(long)]
    provider: Option<String>,
    #[arg(long, help = "Agent CLI binary (default: the agent's name)")]
    bin: Option<String>,
    #[arg(long, help = "Rebuild report.md from finished runs; start no session")]
    report_only: bool,
}

/// One run's entries, most important first.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Decisions {
    task: String,
    run: u32,
    task_sha256: String,
    state: String,
    violations: Vec<String>,
    entries: Vec<String>,
    sessions: Vec<Value>,
}

pub fn run(options: Options) -> Result<()> {
    let opts = super::Options {
        inputs: options.inputs,
        reference: options.reference,
        out: options.out,
        rsdd_repo: options.rsdd_repo,
        v1_ref: String::new(),
        versions: vec![VERSION.to_string()],
        tasks: options.tasks,
        runs: options.runs,
        jobs: options.jobs,
        model: options.model,
        effort: options.effort,
        agent: options.agent,
        provider: options.provider,
        bin: options.bin,
        report_only: options.report_only,
    };
    let opened = open(&opts, &[TASK_TEXT], |repo, _| {
        from_working_tree(repo, PROMPT)
    })?;
    if !opts.report_only {
        run_units(&opened, &opts, process)?;
    }
    let report = build_report(
        &opened.layout.root,
        &opened.setup,
        &opened.tasks,
        opts.runs,
        opened.reference.as_deref(),
    )?;
    write_report(&opened.layout.root, &report)
}

fn process(env: &Env, unit: &Unit) -> Result<String> {
    let dir = run_dir(&env.layout.root, unit);
    let task_text = fs::read(env.inputs.join("tasks").join(&unit.task).join(TASK_TEXT))?;
    let task_sha256 = sha256_bytes(&task_text);
    let mut notes = Vec::new();
    let decisions = keep_or_run(
        &dir,
        DECISIONS_FILE,
        "list",
        &mut notes,
        |d: &Decisions| d.state == "done",
        || list_decisions(env, unit, &dir, &task_text, &task_sha256),
    )?;
    if decisions.task_sha256 != task_sha256 {
        bail!("the task text changed since this run; use a new output directory");
    }
    notes.push(format!(
        "list {}: {} entries{}",
        decisions.state,
        decisions.entries.len(),
        if decisions.violations.is_empty() {
            String::new()
        } else {
            format!(", {} violation notes", decisions.violations.len())
        }
    ));
    if decisions.state == "done"
        && let Some(reference) = env.reference
    {
        let result = run_match(env, unit, &dir, &decisions.entries, &[], reference)?;
        notes.push(format!(
            "match {}: {} pairs",
            result.state,
            result.matches.len()
        ));
    }
    Ok(notes.join("; "))
}

fn list_decisions(
    env: &Env,
    unit: &Unit,
    dir: &Path,
    task_text: &[u8],
    task_sha256: &str,
) -> Result<Decisions> {
    fs::create_dir_all(dir)?;
    let staging = staging(env, unit, ROLE)?;
    let task_file = staging.join(TASK_TEXT);
    fs::write(&task_file, task_text)?;
    let prompt = render(
        brief_body(&env.briefs[&unit.version]),
        &[("TASK_FILE", &path_text(&task_file))],
    )?;
    let checked = checked_session(env, dir, &staging, ROLE, &prompt, violations, send_back)?;
    let mut notes = checked.violations;
    // An output that cannot be read as a list is a failed run, not a run that
    // found nothing. Smaller format errors are recorded and the list is kept.
    let entries = entries(&checked.final_text);
    let failed = checked.failed || entries.is_none();
    let mut entries = entries.unwrap_or_default();
    if entries.len() > MAX_ENTRIES {
        notes.push(format!(
            "only the first {MAX_ENTRIES} of {} entries are used",
            entries.len()
        ));
        entries.truncate(MAX_ENTRIES);
    }
    let decisions = Decisions {
        task: unit.task.clone(),
        run: unit.run,
        task_sha256: task_sha256.to_string(),
        state: if failed { "failed" } else { "done" }.to_string(),
        violations: notes,
        entries,
        sessions: checked.sessions,
    };
    write_json(&dir.join(DECISIONS_FILE), &decisions)?;
    Ok(decisions)
}

fn send_back(violations: &[String]) -> String {
    let mut text = String::from("Your list breaks the required output format:\n\n");
    for violation in violations {
        let _ = writeln!(text, "- {violation}");
    }
    text.push_str("\nReturn the whole list again, corrected, in the required format.\n");
    text
}

/// The entries in full, or `None` if the output has no readable list.
fn entries(text: &str) -> Option<Vec<String>> {
    let section = decision_section(text);
    if section.blocks.is_empty() && !section.says_no_decisions() {
        return None;
    }
    Some(
        section
            .blocks
            .into_iter()
            .map(|b| b.text.trim().to_string())
            .collect(),
    )
}

fn violations(text: &str) -> Vec<String> {
    let section = decision_section(text);
    if !section.found {
        return vec!["the output has no `## Decisions to confirm` section".to_string()];
    }
    let mut found = Vec::new();
    if section.blocks.is_empty() && !section.says_no_decisions() {
        found.push(
            "the section has no numbered entries and does not say that no important decisions were found"
                .to_string(),
        );
    }
    if section.blocks.len() > MAX_ENTRIES {
        found.push(format!(
            "{} entries; at most {MAX_ENTRIES} are allowed",
            section.blocks.len()
        ));
    }
    for (index, block) in section.blocks.iter().enumerate() {
        let expected = index as u32 + 1;
        if block.number != Some(expected) {
            found.push(format!(
                "entry `{}` should be numbered {expected}",
                block.title
            ));
        }
        found.extend(
            entry_violations(block)
                .into_iter()
                .map(|v| format!("entry {expected}: {v}")),
        );
    }
    found
}

fn entry_violations(block: &Block) -> Vec<String> {
    let mut found = Vec::new();
    if block.title.is_empty() {
        found.push("no title".to_string());
    }
    for label in ["Question", "Why"] {
        let marker = format!("- **{label}:**");
        let values: Vec<&str> = block
            .text
            .lines()
            .filter_map(|line| line.strip_prefix(&marker))
            .collect();
        if values.len() != 1 || values[0].trim().is_empty() {
            found.push(format!("needs exactly one filled `{marker}` line"));
        }
    }
    let mut lines = block
        .text
        .lines()
        .skip_while(|line| line.trim_end() != "- **Alternatives:**");
    if lines.next().is_none() {
        found.push("no `- **Alternatives:**` line".to_string());
        return found;
    }
    let labels: Vec<&str> = lines
        .filter_map(|line| line.trim_start().strip_prefix("- **"))
        .filter_map(|rest| rest.split_once(":**"))
        .filter(|(_, answer)| !answer.trim().is_empty())
        .map(|(label, _)| label)
        .collect();
    if labels != ["A", "B"] && labels != ["A", "B", "C"] {
        found.push("needs 2 or 3 filled alternatives, labelled A, B and C in order".to_string());
    }
    found
}

#[derive(Debug, Clone, Serialize)]
struct RunScore {
    run: u32,
    entries: usize,
    raised_strict: Vec<usize>,
    raised_lenient: Vec<usize>,
    raised_strict_first_5: Vec<usize>,
    absent_strict: Vec<usize>,
    absent_lenient: Vec<usize>,
    off_list_strict: usize,
    off_list_lenient: usize,
    violations: usize,
}

fn score_run(decisions: &Decisions, result: &MatchResult) -> RunScore {
    let entries = decisions.entries.len();
    let raised = |lenient: bool, within: usize| -> Vec<usize> {
        let items: BTreeSet<usize> = result
            .matches
            .iter()
            .filter(|m| (lenient || m.reading == Reading::Strict) && m.question <= within)
            .map(|m| m.item)
            .collect();
        items.into_iter().collect()
    };
    let absent = |raised: &[usize]| (1..=result.items).filter(|i| !raised.contains(i)).collect();
    let off_list = |lenient: bool| {
        let matched: BTreeSet<usize> = result
            .matches
            .iter()
            .filter(|m| lenient || m.reading == Reading::Strict)
            .map(|m| m.question)
            .collect();
        entries - matched.len()
    };
    let raised_strict = raised(false, entries);
    let raised_lenient = raised(true, entries);
    RunScore {
        run: decisions.run,
        entries,
        raised_strict_first_5: raised(false, REVIEWER_LIMIT),
        absent_strict: absent(&raised_strict),
        absent_lenient: absent(&raised_lenient),
        raised_strict,
        raised_lenient,
        off_list_strict: off_list(false),
        off_list_lenient: off_list(true),
        violations: decisions.violations.len(),
    }
}

struct TaskScores {
    task: String,
    items: Vec<Item>,
    runs: Vec<RunScore>,
}

const COLUMNS: &str = "Entries | Raised | Raised by entries 1–5, strict | Absent | Entries off the list | Runs sent back |\n| ---: | ---: | ---: | ---: | ---: | ---: |";

/// One table row over groups of runs; the counts are summed within a group.
fn cells(groups: &[Vec<&RunScore>]) -> String {
    let col = |f: &dyn Fn(&RunScore) -> usize| -> Vec<usize> {
        groups
            .iter()
            .map(|runs| runs.iter().map(|r| f(r)).sum())
            .collect()
    };
    format!(
        "| {} | {} | {} | {} | {} | {} |",
        spread(&col(&|r| r.entries)),
        pair(
            &col(&|r| r.raised_strict.len()),
            &col(&|r| r.raised_lenient.len())
        ),
        spread(&col(&|r| r.raised_strict_first_5.len())),
        pair(
            &col(&|r| r.absent_strict.len()),
            &col(&|r| r.absent_lenient.len())
        ),
        pair(&col(&|r| r.off_list_strict), &col(&|r| r.off_list_lenient)),
        spread(&col(&|r| usize::from(r.violations > 0))),
    )
}

fn build_report(
    root: &Path,
    setup: &Setup,
    tasks: &[String],
    runs: u32,
    reference: Option<&Path>,
) -> Result<(String, Value)> {
    let mut missing = Vec::new();
    let mut scores = Vec::new();
    for task in tasks {
        let (items, reference_sha256) = match reference {
            Some(dir) => {
                let text = fs::read_to_string(dir.join(format!("{task}.md")))?;
                (reference::parse(&text)?, sha256_bytes(text.as_bytes()))
            }
            None => (Vec::new(), String::new()),
        };
        let mut found = Vec::new();
        for run in 1..=runs {
            let dir = run_dir(
                root,
                &Unit {
                    task: task.clone(),
                    version: VERSION.to_string(),
                    run,
                },
            );
            let decisions: Option<Decisions> = read_json(&dir.join(DECISIONS_FILE)).ok();
            let result: Option<MatchResult> = if reference.is_some() {
                read_json(&dir.join(MATCH_FILE)).ok()
            } else {
                Some(MatchResult {
                    reference_sha256: String::new(),
                    items: 0,
                    questions: 0,
                    noticed: 0,
                    state: "done".to_string(),
                    error: None,
                    matches: Vec::new(),
                })
            };
            match (decisions, result) {
                (Some(d), Some(m))
                    if d.state == "done"
                        && m.state == "done"
                        && m.reference_sha256 == reference_sha256 =>
                {
                    found.push(score_run(&d, &m))
                }
                _ => missing.push(format!("{task} run {run}")),
            }
        }
        scores.push(TaskScores {
            task: task.clone(),
            items,
            runs: found,
        });
    }

    let mut out = String::new();
    out.push_str("# Offline diagnostic: open decisions from the task text alone\n\n");
    out.push_str("**Tasks 1–5 are tuning data.** This is a diagnostic. It does not show that RSDD works.\n\n");
    out.push_str("**The agent saw only the task text.** It had no diff, no repository and no reference list, and was told that the code is not available.\n\n");
    let _ = writeln!(
        out,
        "**Limits differ.** The agent may list up to {MAX_ENTRIES} decisions, the RSDD reviewer asks at most {REVIEWER_LIMIT} questions. When comparing the two, use the column for entries 1–{REVIEWER_LIMIT}.\n"
    );
    let _ = writeln!(out, "## Setup\n");
    let _ = writeln!(
        out,
        "- Model: `{}`, effort: `{}`",
        setup.model,
        setup.effort.as_deref().unwrap_or("default")
    );
    let _ = writeln!(
        out,
        "- Agent CLI: `{}` {}",
        setup.agent, setup.agent_version
    );
    let brief = &setup.briefs[VERSION];
    let _ = writeln!(
        out,
        "- Prompt: `{PROMPT}`, {} (sha256 `{}`)",
        brief.source,
        &brief.sha256[..12]
    );
    let _ = writeln!(
        out,
        "- Matching: `{MATCH_PROMPT}` (sha256 `{}`), one fresh session per run, which sees the task, the reference list and the numbered entries. Up to {MATCH_TRIES} attempts if its output is invalid.",
        &setup.match_prompt_sha256[..12]
    );
    let _ = writeln!(out, "- Runs per task: {runs}, in fresh sessions.");
    let _ = writeln!(
        out,
        "- Cells show the mean over runs and the range in brackets. `a / b` gives the strict reading, then the lenient reading, when they differ. The lenient reading includes the strict one.\n"
    );
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "**Incomplete:** {} runs have no finished list and match against the current reference list and are left out: {}.\n",
            missing.len(),
            missing.join(", ")
        );
    }

    let by_run: Vec<Vec<&RunScore>> = (1..=runs)
        .map(|run| {
            scores
                .iter()
                .flat_map(|t| t.runs.iter().filter(move |r| r.run == run))
                .collect::<Vec<_>>()
        })
        .filter(|group: &Vec<_>| !group.is_empty())
        .collect();
    let _ = writeln!(out, "## Summary over all tasks\n");
    let _ = writeln!(
        out,
        "Per run index, the counts are summed over the tasks; the cell gives the mean of these sums and their range. Run indices are not paired across tasks in any meaningful way, so the range is indicative.\n"
    );
    let _ = writeln!(out, "| {COLUMNS}\n{}\n", cells(&by_run));
    if reference.is_some() {
        let total: usize = scores.iter().map(|t| t.items.len()).sum();
        let _ = writeln!(out, "Reference items in all tasks: {total}.\n");
    } else {
        let _ = writeln!(
            out,
            "No reference list was given: only entry counts are meaningful.\n"
        );
    }

    let _ = writeln!(out, "## Per task\n");
    let mut task_rows = Vec::new();
    for TaskScores { task, items, runs } in &scores {
        let _ = writeln!(out, "### {task} ({} reference items)\n", items.len());
        let groups: Vec<Vec<&RunScore>> = runs.iter().map(|r| vec![r]).collect();
        let _ = writeln!(out, "| {COLUMNS}\n{}\n", cells(&groups));
        let mut item_rows = Vec::new();
        if !items.is_empty() {
            let _ = writeln!(
                out,
                "Per item: in how many runs it was raised.\n\n| Item | Strict | Lenient | Strict, entries 1–{REVIEWER_LIMIT} |\n| --- | ---: | ---: | ---: |"
            );
        }
        for item in items {
            let count = |f: &dyn Fn(&RunScore) -> &Vec<usize>| {
                runs.iter().filter(|r| f(r).contains(&item.item)).count()
            };
            let strict = count(&|r| &r.raised_strict);
            let lenient = count(&|r| &r.raised_lenient);
            let first = count(&|r| &r.raised_strict_first_5);
            let n = runs.len();
            let _ = writeln!(
                out,
                "| {}. {} | {strict}/{n} | {lenient}/{n} | {first}/{n} |",
                item.item,
                item.text.replace('|', "\\|")
            );
            item_rows.push(json!({
                "item": item.item, "runs": n, "raised_strict": strict,
                "raised_lenient": lenient, "raised_strict_first_5": first
            }));
        }
        out.push('\n');
        for r in runs {
            let _ = writeln!(
                out,
                "- run {}: {} entries, raised {} (strict) / {} (lenient){}",
                r.run,
                r.entries,
                list(&r.raised_strict),
                list(&r.raised_lenient),
                if r.violations > 0 {
                    ", output sent back once"
                } else {
                    ""
                }
            );
        }
        out.push('\n');
        task_rows.push(json!({"task": task, "items": item_rows, "runs": runs}));
    }
    let summary = json!({
        "schema": 1,
        "tuning_data": true,
        "diff_access": false,
        "repository_access": setup.repository_access,
        "setup": setup,
        "missing": missing,
        "tasks": task_rows,
    });
    Ok((out, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = "### 1. Colour\n- **Question:** Which colour?\n- **Why:** w\n- **Alternatives:**\n  - **A:** red\n  - **B:** blue\n";

    fn listed(body: &str) -> String {
        format!("## Decisions to confirm\n\n{body}")
    }

    #[test]
    fn well_formed_lists_pass() {
        let two = format!(
            "{ENTRY}\n{}  - **C:** green\n",
            ENTRY.replace("### 1.", "### 2.")
        );
        let text = format!("```\n{}```\n", listed(&two));
        assert!(violations(&text).is_empty(), "{:?}", violations(&text));
        assert_eq!(entries(&text).unwrap().len(), 2);
        let none = listed("No important decisions were found that the task left open.\n");
        assert!(violations(&none).is_empty());
        assert_eq!(entries(&none), Some(Vec::new()));
    }

    #[test]
    fn broken_lists_are_reported() {
        assert_eq!(entries("Some prose.\n"), None);
        assert_eq!(entries(&listed("Nothing.\n")), None);
        assert_eq!(violations("Some prose.\n").len(), 1);
        for (from, to) in [
            ("### 1.", "### 2."),
            ("- **Question:** Which colour?\n", ""),
            ("- **Why:** w", "- **Why:**"),
            ("- **Alternatives:**\n", ""),
            ("  - **B:** blue\n", ""),
            (
                "  - **B:** blue\n",
                "  - **B:** b\n  - **C:** c\n  - **D:** d\n",
            ),
        ] {
            let text = listed(&ENTRY.replace(from, to));
            assert_eq!(violations(&text).len(), 1, "{text}");
        }
        let many: String = (1..=11)
            .map(|n| ENTRY.replace("### 1.", &format!("### {n}.")))
            .collect();
        assert_eq!(
            violations(&listed(&many)),
            ["11 entries; at most 10 are allowed"]
        );
    }
}
