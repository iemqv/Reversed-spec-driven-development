//! Two-pass reviewer (`rsdd-eval offline-two-pass`).
//!
//! The first pass is a finished `offline-task-only` output directory. Review
//! run i of a task gets the task, the stored diff and list run i of that
//! task. Everything else works as in `rsdd-eval offline`, with one version,
//! `two-pass`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::task_only::{self, DECISIONS_FILE, Decisions};
use super::{
    Opened, RunArgs, SETUP_FILE, STORED_DIFF, Setup, TASK_TEXT, Unit, Wording, build_report,
    from_working_tree, open, process, run_dir, run_units, section_lines, write_report,
};
use crate::sections::{DECISIONS_HEADING, decision_section};
use crate::util::{canonical_dir, read_json, sha256_bytes, write_json};

pub const BRIEF: &str = "skills/rsdd/agents/reviewer-pass2.md";
pub const LIST_FILE: &str = "decisions.md";
/// As `offline::NO_REPO`, but without ruling out the list.
pub const NO_REPO: &str = "not available: the repository is not on this machine. Work from the task, the listed decisions and the diff only, and do not look for the repository elsewhere";
const VERSION: &str = "two-pass";
const ACCOUNTING_HEADING: &str = "## Accounting";
const INTRO: &str = "# Offline check: two-pass reviewer on stored diffs\n\n**Tasks 1–5 are tuning data.** An improvement here shows that the reviewer change does what it was meant to do. It does not show that RSDD works.\n\n**There was no repository.** Each run saw only the task text, the stored diff and a list of up to 10 decisions that another agent had drawn from the task text alone. In real use, the reviewer can open the repository.\n\n";

#[derive(clap::Args)]
pub struct Args {
    #[command(flatten)]
    run: RunArgs,
    #[arg(
        long,
        help = "Finished offline-task-only output directory; review run i uses list run i"
    )]
    lists: PathBuf,
}

/// The first pass as recorded in the setup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Lists {
    prompt_sha256: String,
    model: String,
    effort: Option<String>,
    /// `<task>/<run>` to the sha256 of the list as the reviewer gets it.
    sha256: BTreeMap<String, String>,
}

pub fn run(args: Args) -> Result<()> {
    let opts = args.run.into_options(VERSION);
    let lists_dir = canonical_dir(&args.lists, "lists directory")?;
    let mut opened = open(&opts, &[TASK_TEXT, STORED_DIFF], |repo, _| {
        from_working_tree(repo, BRIEF)
    })?;
    opened
        .layout
        .refuse_root_inside(&lists_dir, "lists directory")?;
    let lists = load_lists(&lists_dir, &opened, opts.runs)?;
    record_lists(&mut opened, &lists_dir, &lists)?;
    opened.deny.push(lists_dir);
    if !opts.report_only {
        run_units(&opened, &opts, |env, unit| {
            process(env, unit, Some(&lists[&key(&unit.task, unit.run)]))
        })?;
    }
    let recorded = opened.setup.lists.as_ref().expect("recorded lists");
    let report = build_report(
        &opened.layout.root,
        &opened.setup,
        &opened.tasks,
        &opts.versions,
        opts.runs,
        opened.reference.as_deref(),
        &Wording {
            intro: INTRO,
            setup_notes: vec![format!(
                "First pass: `{}` (sha256 `{}`), model `{}`, effort `{}`. Review run i used list run i of the same task.",
                task_only::PROMPT,
                &recorded.prompt_sha256[..12],
                recorded.model,
                recorded.effort.as_deref().unwrap_or("default")
            )],
            lenient_items: true,
        },
    )?;
    write_report(&opened.layout.root, &report)
}

fn key(task: &str, run: u32) -> String {
    format!("{task}/{run:02}")
}

/// Every list the runs need, rendered. A missing or unfinished list, or one
/// made from another task text, stops the command before any session.
fn load_lists(dir: &Path, opened: &Opened, runs: u32) -> Result<BTreeMap<String, String>> {
    let mut lists = BTreeMap::new();
    for task in &opened.tasks {
        let task_sha256 = sha256_bytes(&fs::read(
            opened.inputs.join("tasks").join(task).join(TASK_TEXT),
        )?);
        for run in 1..=runs {
            let unit = Unit {
                task: task.clone(),
                version: task_only::VERSION.to_string(),
                run,
            };
            let path = run_dir(dir, &unit).join(DECISIONS_FILE);
            let list: Decisions =
                read_json(&path).with_context(|| format!("no list for {task} run {run}"))?;
            if list.state != "done" {
                bail!("the list {} is not finished", path.display());
            }
            if list.task_sha256 != task_sha256 {
                bail!(
                    "the list {} was made from another task text",
                    path.display()
                );
            }
            lists.insert(key(task, run), render_list(&list.entries));
        }
    }
    Ok(lists)
}

fn record_lists(opened: &mut Opened, dir: &Path, lists: &BTreeMap<String, String>) -> Result<()> {
    let source: Setup = read_json(&dir.join(SETUP_FILE))?;
    let Some(prompt) = source.briefs.get(task_only::VERSION) else {
        bail!(
            "{} is not an offline-task-only output directory",
            dir.display()
        );
    };
    let mut current = Lists {
        prompt_sha256: prompt.sha256.clone(),
        model: source.model,
        effort: source.effort,
        sha256: lists
            .iter()
            .map(|(key, text)| (key.clone(), sha256_bytes(text.as_bytes())))
            .collect(),
    };
    if let Some(stored) = &opened.setup.lists {
        // Another selection of tasks or more runs may add lists; a recorded
        // one must stay as it was.
        for (key, sha256) in &stored.sha256 {
            current
                .sha256
                .entry(key.clone())
                .or_insert_with(|| sha256.clone());
        }
        let mut problems = Vec::new();
        if (&current.prompt_sha256, &current.model, &current.effort)
            != (&stored.prompt_sha256, &stored.model, &stored.effort)
        {
            problems.push("the lists come from another first-pass setup".to_string());
        }
        for (key, sha256) in &stored.sha256 {
            if &current.sha256[key] != sha256 {
                problems.push(format!("the list {key} changed"));
            }
        }
        if !problems.is_empty() {
            bail!(
                "the output directory was started with other lists: {}; use a new output directory",
                problems.join("; ")
            );
        }
    }
    if opened.setup.lists.as_ref() != Some(&current) {
        opened.setup.lists = Some(current);
        write_json(&opened.layout.root.join(SETUP_FILE), &opened.setup)?;
    }
    Ok(())
}

/// Numbered from 1 whatever numbers the first pass wrote, because the
/// accounting refers to entries by position.
fn render_list(entries: &[String]) -> String {
    let mut text = String::from("# Listed decisions\n");
    if entries.is_empty() {
        text.push_str("\nThe list is empty.\n");
    }
    for (index, entry) in entries.iter().enumerate() {
        let section = decision_section(&format!("{DECISIONS_HEADING}\n{entry}"));
        let title = section.blocks.first().map_or("", |b| b.title.as_str());
        let body = entry.split_once('\n').map_or("", |(_, body)| body);
        let _ = writeln!(text, "\n### {}. {title}\n{body}", index + 1);
    }
    text
}

/// Checks that the accounting names every listed decision once, in order,
/// and every question at least once.
pub fn accounting_violations(text: &str, list: &str) -> Vec<String> {
    let listed = list.lines().filter(|l| l.starts_with("### ")).count();
    let questions = decision_section(text).blocks.len();
    let lines = section_lines(text, ACCOUNTING_HEADING);
    if lines.is_empty() && listed + questions == 0 {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut labels = Vec::new();
    let mut asked = vec![false; questions];
    for line in &lines {
        let parsed = line
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .and_then(|(tag, rest)| tag.split_once(',').map(|(l, s)| (l.trim(), s.trim(), rest)));
        let Some((label, status, rest)) = parsed else {
            found.push(format!(
                "accounting line `{line}` does not start with `[L<n>, <status>]` or `[diff, <status>]`"
            ));
            continue;
        };
        if label != "diff" {
            labels.push(label.to_string());
        }
        let number = status
            .strip_prefix("asked ")
            .and_then(|n| n.parse::<usize>().ok());
        match (status, number) {
            (_, Some(n)) if (1..=questions).contains(&n) => asked[n - 1] = true,
            ("noticed", _) => {}
            ("dropped", _) if [" — ", " – ", " - "].iter().any(|dash| rest.contains(dash)) => {}
            ("dropped", _) => found.push(format!("accounting line `{line}` gives no reason")),
            _ => found.push(format!(
                "accounting line `{line}` has status `{status}`; use `asked <number of a question>`, `noticed` or `dropped`"
            )),
        }
    }
    let expected: Vec<String> = (1..=listed).map(|n| format!("L{n}")).collect();
    if labels != expected {
        found.push(format!(
            "`{ACCOUNTING_HEADING}` must have exactly one line for each of the {listed} listed decisions, in order; it has {}",
            if labels.is_empty() {
                "none".to_string()
            } else {
                labels.join(", ")
            }
        ));
    }
    for (index, _) in asked.iter().enumerate().filter(|(_, seen)| !**seen) {
        found.push(format!(
            "question {} has no line in `{ACCOUNTING_HEADING}`",
            index + 1
        ));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_renumbered_by_position() {
        let entries = ["### 4. Colour\n- **Question:** q", "### Size\n- **Why:** w"];
        let text = render_list(&entries.map(str::to_string));
        assert_eq!(
            text,
            "# Listed decisions\n\n### 1. Colour\n- **Question:** q\n\n### 2. Size\n- **Why:** w\n"
        );
        assert!(render_list(&[]).contains("The list is empty."));
    }

    #[test]
    fn accounting_must_cover_the_list_and_the_questions() {
        let list = "### 1. a\n\n### 2. b\n";
        let review = |accounting: &str| {
            format!("## Decisions to confirm\n\n### 1. a\n- x\n\n## Accounting\n{accounting}")
        };
        let good =
            "- [L1, asked 1] a\n- [L2, dropped] b —\n  the task settles it\n- [diff, noticed] c\n";
        assert!(accounting_violations(&review(good), list).is_empty());
        for bad in [
            "- [L1, asked 1] a\n",
            "- [L2, noticed] b\n- [L1, asked 1] a\n",
            "- [L1, noticed] a\n- [L2, noticed] b\n",
            "- [L1, asked 1] a\n- [L2, dropped] b\n",
            "- [L1, asked 1] a\n- [L2, open] b\n",
        ] {
            assert_eq!(accounting_violations(&review(bad), list).len(), 1, "{bad}");
        }
        let nothing = "## Decisions to confirm\n\nNo important decisions were found that the task left open.\n";
        assert!(accounting_violations(nothing, "# Listed decisions\n").is_empty());
        assert_eq!(accounting_violations(nothing, list).len(), 1);
    }
}
