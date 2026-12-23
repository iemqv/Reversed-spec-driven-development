//! report.md and summary.json of the benchmark.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::{Value, json};

use super::owner::{Extent, Importance};
use super::score::{Score, Suite};
use super::{
    Bench, HYBRID, RUN_FILE, RunRecord, SCORE_FILE, Task, VARIANTS, baseline_path, run_dir,
    starts_from, stats,
};
use crate::util::{read_json, sha256_bytes};

/// What the command line asked for.
pub struct Request<'a> {
    /// Empty with --report-only: every variant with runs.
    pub variants: &'a [&'static str],
    pub runs: u32,
    pub report_only: bool,
}

pub struct Finished<'a> {
    pub bench: usize,
    pub task: &'a Task,
    pub variant: &'static str,
    pub record: RunRecord,
    pub score: Score,
    /// The run of another variant that this one started from.
    start: Option<(RunRecord, Score)>,
}

impl Finished<'_> {
    /// The coder's session of this run, or of the run it started from,
    /// left the repository as it was.
    fn coder_changed_nothing(&self) -> bool {
        // Older records have no field, but there a run without a fixer shows it.
        let idle = |record: &RunRecord| {
            record.coder_changed_nothing
                || (starts_from(&record.variant).is_none()
                    && record.variant != HYBRID
                    && record.diff_sha256.as_ref() == Some(&sha256_bytes(b"")))
        };
        idle(&self.record) || self.start.as_ref().is_some_and(|(record, _)| idle(record))
    }
}

pub struct TaskRef<'a> {
    pub bench: usize,
    pub task: &'a Task,
    /// With the benchmark's name in a joint report.
    pub label: String,
}

impl TaskRef<'_> {
    pub fn is(&self, run: &Finished) -> bool {
        run.bench == self.bench && run.task.id == self.task.id
    }
}

/// Passed and total.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Share {
    pub passed: usize,
    pub of: usize,
}

impl Share {
    fn add(&mut self, passed: bool) {
        self.add_weight(passed, 1);
    }

    pub fn add_weight(&mut self, passed: bool, weight: usize) {
        self.passed += if passed { weight } else { 0 };
        self.of += weight;
    }

    pub fn join(&mut self, other: Share) {
        self.passed += other.passed;
        self.of += other.of;
    }

    pub fn percent(self) -> Option<f64> {
        (self.of > 0).then(|| 100.0 * self.passed as f64 / self.of as f64)
    }

    fn text_with_percent(self) -> String {
        match self.percent() {
            Some(percent) => format!("{} ({percent:.0} %)", self.text()),
            None => self.text(),
        }
    }

    fn text(self) -> String {
        if self.of == 0 {
            "–".to_string()
        } else {
            format!("{}/{}", self.passed, self.of)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct Totals {
    runs: usize,
    requirements: Share,
    /// Passed and total weight.
    weighted: Share,
    weight_3: Share,
    by_class: BTreeMap<String, Share>,
    naive_fails: Share,
    basic_ok: Share,
    visible_original_ok: Share,
    visible_final_ok: Share,
    /// Everything the human answered, confirmations included.
    questions: usize,
    revealing: usize,
    unimportant: usize,
    uncovered: usize,
    /// Requests to confirm something that revealed nothing.
    empty_confirmations: usize,
    /// Beyond the limit; not among the questions.
    unanswered: usize,
    runs_beyond_limit: usize,
    revealed: usize,
    revealed_fully: usize,
    revealed_but_failing: usize,
    /// Only for a variant that starts from another's run, against that run.
    fixed: Option<usize>,
    regressions: Option<usize>,
    sessions: usize,
    cost_usd: f64,
    sessions_without_cost: usize,
    session_seconds: f64,
    refused_calls: usize,
    turn_caps_hit: usize,
    coder_changed_nothing: usize,
    flagged_runs: usize,
}

/// Requirement id to whether some answer stated it in full.
fn revealed(record: &RunRecord) -> BTreeMap<&str, bool> {
    let mut found = BTreeMap::new();
    for reveal in record.questions.iter().flat_map(|q| &q.answer.revealed) {
        *found.entry(reveal.id.as_str()).or_insert(false) |= reveal.extent == Extent::Full;
    }
    found
}

fn add_up(runs: &[&Finished]) -> Totals {
    let mut t = Totals::default();
    for run in runs {
        t.runs += 1;
        for (id, passed) in &run.score.requirements {
            let requirement = &run.task.requirements[id];
            t.requirements.add(*passed);
            t.weighted.add_weight(*passed, requirement.weight);
            if requirement.weight == 3 {
                t.weight_3.add(*passed);
            }
            t.by_class
                .entry(requirement.class.clone())
                .or_default()
                .add(*passed);
            if !requirement.naive_passes {
                t.naive_fails.add(*passed);
            }
        }
        t.basic_ok.add(run.score.basic);
        t.visible_original_ok.add(run.score.visible_original.ok());
        t.visible_final_ok.add(run.score.visible_final.ok());
        for question in &run.record.questions {
            t.questions += 1;
            match question.answer.importance {
                _ if !question.answer.revealed.is_empty() => t.revealing += 1,
                Importance::Important => t.revealing += 1,
                Importance::Unimportant => t.unimportant += 1,
                Importance::Uncovered => t.uncovered += 1,
                Importance::Confirmation => t.empty_confirmations += 1,
            }
        }
        t.unanswered += run.record.unanswered.len();
        t.runs_beyond_limit += usize::from(!run.record.unanswered.is_empty());
        t.coder_changed_nothing += usize::from(run.coder_changed_nothing());
        for (id, full) in revealed(&run.record) {
            t.revealed += 1;
            t.revealed_fully += usize::from(full);
            t.revealed_but_failing += usize::from(!run.score.requirements[id]);
        }
        let mut records = vec![&run.record];
        if let Some((record, start)) = &run.start {
            records.push(record);
            let count = |before: bool, after: bool| {
                run.score
                    .requirements
                    .iter()
                    .filter(|(id, now)| start.requirements[*id] == before && **now == after)
                    .count()
            };
            *t.fixed.get_or_insert(0) += count(false, true);
            *t.regressions.get_or_insert(0) += count(true, false);
        }
        for session in records.iter().flat_map(|r| &r.sessions) {
            t.sessions += 1;
            t.session_seconds += session.seconds;
            t.refused_calls += session.refused_calls;
            match session.cost_usd {
                Some(cost) => t.cost_usd += cost,
                None => t.sessions_without_cost += 1,
            }
        }
        t.turn_caps_hit += usize::from(run.record.turn_cap_hit);
        t.flagged_runs += usize::from(records.iter().any(|r| !r.audit.is_empty()));
    }
    t
}

fn table(out: &mut String, columns: &[(&str, Totals)]) {
    let _ = write!(out, "| |");
    for (variant, _) in columns {
        let _ = write!(out, " {variant} |");
    }
    let _ = writeln!(out, "\n| --- |{}", " ---: |".repeat(columns.len()));
    let mut row = |name: &str, value: &dyn Fn(&Totals) -> String| {
        let _ = write!(out, "| {name} |");
        for (_, totals) in columns {
            let _ = write!(out, " {} |", value(totals));
        }
        out.push('\n');
    };
    let count = |n: Option<usize>| n.map_or("–".to_string(), |n| n.to_string());
    row("Finished runs", &|t| t.runs.to_string());
    row("**Hidden requirements passed**", &|t| {
        t.requirements.text_with_percent()
    });
    row("**… by weight**", &|t| t.weighted.text_with_percent());
    row("**… of weight 3**", &|t| t.weight_3.text_with_percent());
    row("**… that naive code fails**", &|t| {
        t.naive_fails.text_with_percent()
    });
    let classes: BTreeSet<&String> = columns
        .iter()
        .flat_map(|(_, t)| t.by_class.keys())
        .collect();
    for class in classes {
        row(&format!("… of class `{class}`"), &|t| {
            t.by_class
                .get(class)
                .copied()
                .unwrap_or_default()
                .text_with_percent()
        });
    }
    row("Runs with basic hidden tests passing", &|t| {
        t.basic_ok.text()
    });
    row("Runs with the original visible tests passing", &|t| {
        t.visible_original_ok.text()
    });
    row("Runs with the final visible tests passing", &|t| {
        t.visible_final_ok.text()
    });
    row("Questions put to the human", &|t| t.questions.to_string());
    row("… per task and run", &|t| ratio(t.questions, t.runs));
    row("… that reveal something", &|t| t.revealing.to_string());
    row("… unimportant", &|t| t.unimportant.to_string());
    row("… not covered by the intent", &|t| {
        t.uncovered.to_string()
    });
    row("… confirmations that reveal nothing", &|t| {
        t.empty_confirmations.to_string()
    });
    row("Questions beyond the limit, not put (runs)", &|t| {
        format!("{} ({})", t.unanswered, t.runs_beyond_limit)
    });
    row("Requirements revealed (in full)", &|t| {
        format!("{} ({})", t.revealed, t.revealed_fully)
    });
    row("Requirements revealed per question", &|t| {
        ratio(t.revealed, t.questions)
    });
    row("Requirements revealed but failing", &|t| {
        t.revealed_but_failing.to_string()
    });
    row("Requirements fixed since the run it started from", &|t| {
        count(t.fixed)
    });
    row("Regressions against that run", &|t| count(t.regressions));
    row("Sessions", &|t| t.sessions.to_string());
    row("Cost, USD", &|t| {
        let missing = if t.sessions_without_cost > 0 {
            format!(" (+{} sessions unknown)", t.sessions_without_cost)
        } else {
            String::new()
        };
        format!("{:.2}{missing}", t.cost_usd)
    });
    row("Cost per task and run, USD", &|t| {
        if t.runs == 0 {
            "–".to_string()
        } else {
            format!("{:.2}", t.cost_usd / t.runs as f64)
        }
    });
    row("Session time, minutes", &|t| {
        format!("{:.1}", t.session_seconds / 60.0)
    });
    row("Tool calls refused", &|t| t.refused_calls.to_string());
    row("Interviews cut off", &|t| t.turn_caps_hit.to_string());
    row("Runs in which the coder changed nothing", &|t| {
        t.coder_changed_nothing.to_string()
    });
    row("Runs flagged by the audit", &|t| t.flagged_runs.to_string());
    out.push('\n');
}

fn ratio(count: usize, of: usize) -> String {
    if of == 0 {
        "–".to_string()
    } else {
        format!("{:.2}", count as f64 / of as f64)
    }
}

fn suite_note(name: &str, suite: &Suite) -> Option<String> {
    if suite.ok() {
        return None;
    }
    let what = if suite.timed_out {
        "timed out".to_string()
    } else if suite.incomplete {
        "ended early".to_string()
    } else if suite.failed.is_empty() {
        "ran no tests".to_string()
    } else {
        format!(
            "fail: {}",
            suite
                .failed
                .keys()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    Some(format!("the {name} tests {what}"))
}

/// How many runs per task the report expects of a variant: what was asked for
/// now, and what earlier calls started for any task.
fn expected_runs(bench: &Bench, variant: &'static str, request: &Request) -> u32 {
    let chosen = request.variants.contains(&variant);
    if request.report_only && !request.variants.is_empty() && !chosen {
        return 0;
    }
    let started = bench
        .tasks
        .iter()
        .filter_map(|task| {
            let first = run_dir(&bench.layout.root, &task.id, variant, 1);
            std::fs::read_dir(first.parent()?).ok()
        })
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .max()
        .unwrap_or(0);
    match (chosen, request.report_only) {
        (true, false) => started.max(request.runs),
        (true, true) => started.max(1),
        (false, _) => started,
    }
}

fn setup_lines(out: &mut String, bench: &Bench) {
    let setup = &bench.setup;
    let _ = writeln!(
        out,
        "- Model: `{}`, effort: `{}`, for every session, the owner included",
        setup.model,
        setup.effort.as_deref().unwrap_or("default")
    );
    let _ = writeln!(
        out,
        "- Agent CLI: `{}` {}",
        setup.agent, setup.agent_version
    );
    let _ = writeln!(
        out,
        "- Benchmark repository at `{}`",
        &setup.base[..12.min(setup.base.len())]
    );
    let _ = match setup.question_limit {
        Some(limit) => writeln!(
            out,
            "- The human answers at most {limit} questions per task and run, except in `sdd`, which has no limit, and in `sdd-review` and `control-review`, which have it for the message after the code alone"
        ),
        None => writeln!(
            out,
            "- No limit on questions was enforced; the briefs of `rsdd` and `control` name one"
        ),
    };
    let _ = writeln!(
        out,
        "- An interview is cut off after {} owner replies; a test suite after {} s",
        setup.max_turns, setup.test_timeout
    );
    if !bench.changed.is_empty() {
        let _ = writeln!(
            out,
            "- **Changed since these runs were made:** {}. The runs and scores are the old ones; classes and weights are read from the files as they are now.",
            bench.changed.join("; ")
        );
    }
}

/// What must be equal for a joint report to compare like with like.
fn setup_differences(benches: &[&Bench]) -> Vec<&'static str> {
    let first = &benches[0].setup;
    let prompts = |bench: &Bench| -> BTreeMap<String, String> {
        let mut hashes = bench.setup.sha256.clone();
        hashes.retain(|key, _| key != "project" && !key.starts_with("task "));
        hashes
    };
    let differs = |same: &dyn Fn(&Bench) -> bool| !benches.iter().all(|b| same(b));
    let mut found = Vec::new();
    for (what, different) in [
        ("model", differs(&|b| b.setup.model == first.model)),
        ("effort", differs(&|b| b.setup.effort == first.effort)),
        (
            "agent version",
            differs(&|b| b.setup.agent_version == first.agent_version),
        ),
        (
            "question limit",
            differs(&|b| b.setup.question_limit == first.question_limit),
        ),
        (
            "turn cap",
            differs(&|b| b.setup.max_turns == first.max_turns),
        ),
        ("prompts", differs(&|b| prompts(b) == prompts(benches[0]))),
    ] {
        if different {
            found.push(what);
        }
    }
    found
}

/// The report over one benchmark, or over several together.
pub fn build(benches: &[&Bench], request: &Request) -> Result<(String, Value)> {
    let joint = benches.len() > 1;
    let mut finished = Vec::new();
    let mut missing = Vec::new();
    let mut tasks = Vec::new();
    // Runs per task of each variant, for every benchmark.
    let mut expected: Vec<BTreeMap<&'static str, u32>> = Vec::new();
    for (index, bench) in benches.iter().enumerate() {
        let runs_of: BTreeMap<&'static str, u32> = VARIANTS
            .iter()
            .map(|variant| (*variant, expected_runs(bench, variant, request)))
            .collect();
        for task in &bench.tasks {
            let label = if joint {
                format!("{} / {}", bench.name, task.id)
            } else {
                task.id.clone()
            };
            let load = |variant: &str, run: u32| -> Option<(RunRecord, Score)> {
                let dir = run_dir(&bench.layout.root, &task.id, variant, run);
                let record: RunRecord = read_json(&dir.join(RUN_FILE)).ok()?;
                let score: Score = read_json(&dir.join(SCORE_FILE)).ok()?;
                (record.state == "done").then_some((record, score))
            };
            for variant in VARIANTS {
                for run in 1..=runs_of[variant] {
                    let Some((record, score)) = load(variant, run) else {
                        missing.push(format!("{label} {variant} run {run}"));
                        continue;
                    };
                    if !score.requirements.keys().eq(task.requirements.keys()) {
                        bail!(
                            "{label} {variant} run {run} was scored against other requirements than the task has now"
                        );
                    }
                    finished.push(Finished {
                        bench: index,
                        task,
                        variant,
                        record,
                        score,
                        start: starts_from(variant).and_then(|base| load(base, run)),
                    });
                }
            }
            tasks.push(TaskRef {
                bench: index,
                task,
                label,
            });
        }
        expected.push(runs_of);
    }
    let variants: Vec<&'static str> = VARIANTS
        .iter()
        .copied()
        .filter(|v| expected.iter().any(|runs| runs[v] > 0))
        .collect();
    let of = |selected: &dyn Fn(&Finished) -> bool| -> Vec<(&'static str, Totals)> {
        variants
            .iter()
            .map(|variant| {
                let runs: Vec<&Finished> = finished
                    .iter()
                    .filter(|f| f.variant == *variant && selected(f))
                    .collect();
                (*variant, add_up(&runs))
            })
            .collect()
    };

    let mut out = String::from("# Synthetic benchmark with a simulated owner\n\n");
    out.push_str("**The projects, the tasks, the intent and the hidden tests are synthetic, and a model plays the owner.** The scores say how well a method finds and carries out the intent that was written for these tasks, not how it does with real people and projects.\n\n## Setup\n\n");
    for (bench, runs) in benches.iter().zip(&expected) {
        if joint {
            let _ = writeln!(out, "### {}\n", bench.name);
        }
        setup_lines(&mut out, bench);
        let runs: Vec<String> = variants
            .iter()
            .map(|v| format!("{v} {}", runs[v]))
            .collect();
        let _ = writeln!(
            out,
            "- {} tasks; runs per task: {}",
            bench.tasks.len(),
            runs.join(", ")
        );
        if joint {
            out.push('\n');
        }
    }
    if joint {
        out.push_str("### Reading the numbers\n\n");
        let differences = setup_differences(benches);
        if !differences.is_empty() {
            let _ = writeln!(
                out,
                "- **The benchmarks were run with different setups:** {}.",
                differences.join(", ")
            );
        }
    }
    out.push_str("- `rsdd` and `rsdd-list` start from the result of `direct` for the same task and run, `sdd-review` from that of `sdd-capped`, `control-review` from that of `control-list`. Their sessions, cost, time and audit flags include those of the run they start from, so the columns must not be added up. Their questions and what these reveal do not: for `sdd-review` they are those of the message after the code, and the human has also answered the interview in `sdd-capped`; the same holds for `control-review` and the message in `control-list`. `hybrid` has a coder of its own.\n");
    out.push_str("- A requirement passes if all its hidden tests pass. By weight, it counts as often as its weight says.\n");
    out.push_str("- Every item the human answered counts as one question, requests to confirm something included. A list of decisions that stand unless the human objects is one item. The owner session splits an interview message into items and classes them all. A question beyond the limit never reaches the human.\n");
    out.push_str(
        "- Costs are the CLI's own estimates. Failed runs that were repeated are not included.\n\n",
    );
    if expected
        .iter()
        .flat_map(|runs| variants.iter().map(|v| runs[v]))
        .collect::<BTreeSet<_>>()
        .len()
        > 1
    {
        out.push_str("**Unequal numbers of runs:** compare shares, means and figures per run, not totals. A variant with one run shows nothing about its spread.\n\n");
    }
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "**Incomplete:** {} runs are not finished and left out, so the columns may cover different tasks: {}.\n",
            missing.len(),
            missing.join(", ")
        );
    }

    let totals = of(&|_| true);
    out.push_str("## All tasks\n\n");
    table(&mut out, &totals);
    let over_runs = stats::over_runs(&mut out, &finished, &tasks, &variants);
    let paired = stats::paired(&mut out, &finished, &tasks);
    let mut bench_rows = Vec::new();
    for (index, bench) in benches.iter().enumerate() {
        let columns = of(&|f| f.bench == index);
        if joint {
            let _ = writeln!(out, "## All tasks of {}\n", bench.name);
            table(&mut out, &columns);
        }
        bench_rows.push(json!({
            "name": bench.name, "setup": bench.setup, "changed_since": bench.changed,
            "runs_per_task": expected[index], "total": as_map(&columns)
        }));
    }

    let mut task_rows = Vec::new();
    for task_ref in &tasks {
        let (bench, task) = (benches[task_ref.bench], task_ref.task);
        let _ = writeln!(out, "## {}\n", task_ref.label);
        let columns = of(&|f| task_ref.is(f));
        table(&mut out, &columns);

        let baseline: Option<Score> = read_json(&baseline_path(bench, task)).ok();
        let before = |id: &str| baseline.as_ref()?.requirements.get(id).copied();
        out.push_str("Runs in which each requirement passes; `R` counts the runs in which an answer revealed it. `Before` is the untouched repository.\n\n| Requirement | Class | Weight | Naive passes | Before |");
        for variant in &variants {
            let _ = write!(out, " {variant} |");
        }
        let _ = writeln!(
            out,
            "\n| --- | --- | ---: | --- | --- |{}",
            " --- |".repeat(variants.len())
        );
        let mut matrix = Vec::new();
        let mut requirements: Vec<_> = task.requirements.iter().collect();
        requirements.sort_by_key(|(id, _)| (id.len(), *id));
        for (id, requirement) in requirements {
            let yes = |value: bool| if value { "yes" } else { "no" };
            let _ = write!(
                out,
                "| {id}. {} | {} | {} | {} | {} |",
                requirement.title.replace('|', "\\|"),
                requirement.class,
                requirement.weight,
                yes(requirement.naive_passes),
                before(id).map_or("–", yes)
            );
            let mut cells = BTreeMap::new();
            for variant in &variants {
                let mut share = Share::default();
                let mut told = 0;
                for run in finished
                    .iter()
                    .filter(|f| f.variant == *variant && task_ref.is(f))
                {
                    share.add(run.score.requirements[id]);
                    told += usize::from(revealed(&run.record).contains_key(id.as_str()));
                }
                let _ = write!(out, " {}", share.text());
                if told > 0 {
                    let _ = write!(out, " · R {told}");
                }
                out.push_str(" |");
                cells.insert(
                    *variant,
                    json!({"passed": share.passed, "runs": share.of, "revealed": told}),
                );
            }
            out.push('\n');
            matrix.push(json!({
                "requirement": id, "title": requirement.title, "class": requirement.class, "weight": requirement.weight,
                "naive_passes": requirement.naive_passes,
                "before": before(id), "variants": cells
            }));
        }
        out.push('\n');

        for run in finished.iter().filter(|f| task_ref.is(f)) {
            let mut notes = Vec::new();
            if run.coder_changed_nothing() {
                notes.push("**the coder changed nothing in the repository**".to_string());
            }
            if !run.score.basic {
                notes.push("**basic hidden tests fail**".to_string());
            }
            notes.extend(suite_note("original visible", &run.score.visible_original));
            notes.extend(suite_note("final visible", &run.score.visible_final));
            if run.score.hidden.incomplete {
                notes.extend(suite_note("hidden", &run.score.hidden));
            }
            notes.extend(run.record.notes.iter().cloned());
            for flag in &run.record.audit {
                notes.push(format!(
                    "**audit:** session {} used `{}` in a {} call{}",
                    flag.session,
                    flag.finding.path,
                    flag.finding.tool,
                    if flag.finding.failed {
                        ", which failed"
                    } else {
                        ""
                    }
                ));
            }
            for note in notes {
                let _ = writeln!(
                    out,
                    "- {} run {}: {}",
                    run.variant,
                    run.record.run,
                    note.replace('\n', " ")
                );
            }
        }
        out.push('\n');
        task_rows.push(json!({
            "bench": bench.name, "task": task.id, "variants": as_map(&columns), "matrix": matrix
        }));
    }
    let summary = json!({
        "schema": 2,
        "benches": bench_rows,
        "missing": missing,
        "total": as_map(&totals),
        "over_runs": over_runs,
        "paired": paired,
        "tasks": task_rows,
    });
    Ok((out, summary))
}

fn as_map<'a>(columns: &'a [(&'static str, Totals)]) -> BTreeMap<&'static str, &'a Totals> {
    columns
        .iter()
        .map(|(name, totals)| (*name, totals))
        .collect()
}
