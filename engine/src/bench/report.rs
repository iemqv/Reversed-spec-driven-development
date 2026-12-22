//! report.md and summary.json of the benchmark.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::Result;
use serde::Serialize;
use serde_json::{Value, json};

use super::owner::{Extent, Importance};
use super::score::{Score, Suite};
use super::{Bench, DIRECT, RSDD, RUN_FILE, RunRecord, SCORE_FILE, Task, baseline_path, run_dir};
use crate::util::read_json;

struct Finished<'a> {
    task: &'a Task,
    variant: &'a str,
    record: RunRecord,
    score: Score,
    /// The direct run that an rsdd run started from.
    direct: Option<(RunRecord, Score)>,
}

/// Passed and total.
#[derive(Debug, Clone, Copy, Default, Serialize)]
struct Share {
    passed: usize,
    of: usize,
}

impl Share {
    fn add(&mut self, passed: bool) {
        self.passed += usize::from(passed);
        self.of += 1;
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
    by_class: BTreeMap<String, Share>,
    naive_fails: Share,
    basic_ok: Share,
    visible_original_ok: Share,
    visible_final_ok: Share,
    questions: usize,
    important: usize,
    unimportant: usize,
    uncovered: usize,
    confirmations: usize,
    revealed: usize,
    revealed_fully: usize,
    revealed_but_failing: usize,
    /// Only for rsdd, against the direct run it started from.
    fixed: Option<usize>,
    regressions: Option<usize>,
    sessions: usize,
    cost_usd: f64,
    sessions_without_cost: usize,
    session_seconds: f64,
    refused_calls: usize,
    turn_caps_hit: usize,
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
            match question.answer.importance {
                Importance::Important => t.important += 1,
                Importance::Unimportant => t.unimportant += 1,
                Importance::Uncovered => t.uncovered += 1,
                Importance::Confirmation => t.confirmations += 1,
            }
        }
        for (id, full) in revealed(&run.record) {
            t.revealed += 1;
            t.revealed_fully += usize::from(full);
            t.revealed_but_failing += usize::from(!run.score.requirements[id]);
        }
        let mut records = vec![&run.record];
        if let Some((record, direct)) = &run.direct {
            records.push(record);
            let count = |before: bool, after: bool| {
                run.score
                    .requirements
                    .iter()
                    .filter(|(id, now)| direct.requirements[*id] == before && **now == after)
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
    t.questions = t.important + t.unimportant + t.uncovered;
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
    row("**Hidden requirements passed**", &|t| t.requirements.text());
    row("**… that naive code fails**", &|t| t.naive_fails.text());
    let classes: BTreeSet<&String> = columns
        .iter()
        .flat_map(|(_, t)| t.by_class.keys())
        .collect();
    for class in classes {
        row(&format!("… of class `{class}`"), &|t| {
            t.by_class.get(class).copied().unwrap_or_default().text()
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
    row("Questions asked", &|t| t.questions.to_string());
    row("… important", &|t| t.important.to_string());
    row("… unimportant", &|t| t.unimportant.to_string());
    row("… not covered by the intent", &|t| {
        t.uncovered.to_string()
    });
    row("Requests to confirm a summary", &|t| {
        t.confirmations.to_string()
    });
    row("Requirements revealed (in full)", &|t| {
        format!("{} ({})", t.revealed, t.revealed_fully)
    });
    row("Requirements revealed but failing", &|t| {
        t.revealed_but_failing.to_string()
    });
    row("Requirements fixed since direct", &|t| count(t.fixed));
    row("Regressions against direct", &|t| count(t.regressions));
    row("Sessions", &|t| t.sessions.to_string());
    row("Cost, USD", &|t| {
        let missing = if t.sessions_without_cost > 0 {
            format!(" (+{} sessions unknown)", t.sessions_without_cost)
        } else {
            String::new()
        };
        format!("{:.2}{missing}", t.cost_usd)
    });
    row("Session time, minutes", &|t| {
        format!("{:.1}", t.session_seconds / 60.0)
    });
    row("Tool calls refused", &|t| t.refused_calls.to_string());
    row("Interviews cut off", &|t| t.turn_caps_hit.to_string());
    row("Runs flagged by the audit", &|t| t.flagged_runs.to_string());
    out.push('\n');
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

pub fn build(bench: &Bench, variants: &[&'static str], runs: u32) -> Result<(String, Value)> {
    let root = &bench.layout.root;
    let mut finished = Vec::new();
    let mut missing = Vec::new();
    for task in &bench.tasks {
        for run in 1..=runs {
            let load = |variant: &str| -> Option<(RunRecord, Score)> {
                let dir = run_dir(root, &task.id, variant, run);
                let record: RunRecord = read_json(&dir.join(RUN_FILE)).ok()?;
                let score: Score = read_json(&dir.join(SCORE_FILE)).ok()?;
                (record.state == "done").then_some((record, score))
            };
            for variant in variants {
                match load(variant) {
                    Some((record, score)) => finished.push(Finished {
                        task,
                        variant,
                        record,
                        score,
                        direct: if *variant == RSDD { load(DIRECT) } else { None },
                    }),
                    None => missing.push(format!("{} {variant} run {run}", task.id)),
                }
            }
        }
    }
    let of = |task: Option<&str>| -> Vec<(&'static str, Totals)> {
        variants
            .iter()
            .map(|variant| {
                let selected: Vec<&Finished> = finished
                    .iter()
                    .filter(|f| f.variant == *variant && task.is_none_or(|id| f.task.id == id))
                    .collect();
                (*variant, add_up(&selected))
            })
            .collect()
    };

    let setup = &bench.setup;
    let mut out = String::from("# Synthetic benchmark with a simulated owner\n\n");
    out.push_str("**The projects, the tasks, the intent and the hidden tests are synthetic, and a model plays the owner.** The scores say how well a method finds and carries out the intent that was written for these tasks, not how it does with real people and projects.\n\n## Setup\n\n");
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
        "- Benchmark repository at `{}`; runs per task: {runs}",
        &setup.base[..12.min(setup.base.len())]
    );
    let _ = writeln!(
        out,
        "- An sdd interview is cut off after {} owner replies; a test suite after {} s",
        setup.max_turns, setup.test_timeout
    );
    out.push_str("- `rsdd` starts from the result of `direct` for the same task and run. Its sessions, cost, time and audit flags include those of `direct`, so the columns must not be added up.\n");
    out.push_str("- A requirement passes if all its hidden tests pass. Questions are classed by the owner session; requests to confirm a summary are not counted as questions.\n");
    out.push_str(
        "- Costs are the CLI's own estimates. Failed runs that were repeated are not included.\n\n",
    );
    if !missing.is_empty() {
        let _ = writeln!(
            out,
            "**Incomplete:** {} runs are not finished and left out, so the columns may cover different tasks: {}.\n",
            missing.len(),
            missing.join(", ")
        );
    }

    let totals = of(None);
    out.push_str("## All tasks\n\n");
    table(&mut out, &totals);

    let mut task_rows = Vec::new();
    for task in &bench.tasks {
        let _ = writeln!(out, "## {}\n", task.id);
        let columns = of(Some(&task.id));
        table(&mut out, &columns);

        let baseline: Option<Score> = read_json(&baseline_path(bench, task)).ok();
        out.push_str("Runs in which each requirement passes; `R` counts the runs in which an answer revealed it. `Before` is the untouched repository.\n\n| Requirement | Class | Naive passes | Before |");
        for variant in variants {
            let _ = write!(out, " {variant} |");
        }
        let _ = writeln!(
            out,
            "\n| --- | --- | --- | --- |{}",
            " --- |".repeat(variants.len())
        );
        let mut matrix = Vec::new();
        let mut requirements: Vec<_> = task.requirements.iter().collect();
        requirements.sort_by_key(|(id, _)| (id.len(), *id));
        for (id, requirement) in requirements {
            let yes = |value: bool| if value { "yes" } else { "no" };
            let _ = write!(
                out,
                "| {id}. {} | {} | {} | {} |",
                requirement.title.replace('|', "\\|"),
                requirement.class,
                yes(requirement.naive_passes),
                baseline.as_ref().map_or("–", |b| yes(b.requirements[id]))
            );
            let mut cells = BTreeMap::new();
            for variant in variants {
                let mut share = Share::default();
                let mut told = 0;
                for run in finished
                    .iter()
                    .filter(|f| f.variant == *variant && f.task.id == task.id)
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
                "requirement": id, "title": requirement.title, "class": requirement.class,
                "naive_passes": requirement.naive_passes,
                "before": baseline.as_ref().map(|b| b.requirements[id]), "variants": cells
            }));
        }
        out.push('\n');

        for run in finished.iter().filter(|f| f.task.id == task.id) {
            let mut notes = Vec::new();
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
            "task": task.id, "variants": as_map(&columns), "matrix": matrix
        }));
    }
    let summary = json!({
        "schema": 1,
        "setup": setup,
        "missing": missing,
        "total": as_map(&totals),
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
