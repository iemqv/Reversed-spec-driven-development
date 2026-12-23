//! Spread over the runs and paired differences between variants.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{Value, json};

use super::report::{Finished, Share, TaskRef};
use super::{CONTROL, HYBRID, RSDD, SDD_CAPPED};

/// First minus second.
const PAIRS: &[(&str, &str)] = &[
    (HYBRID, CONTROL),
    (RSDD, CONTROL),
    (SDD_CAPPED, CONTROL),
    (HYBRID, RSDD),
];

/// Two measures of the same runs.
const MEASURES: &[(&str, &str)] = &[
    ("requirements", "share of the requirements passed"),
    ("weighted", "weighted share of the requirements passed"),
];

fn share(run: &Finished, measure: &str) -> Share {
    let mut share = Share::default();
    for (id, passed) in &run.score.requirements {
        let weight = match measure {
            "weighted" => run.task.requirements[id].weight,
            _ => 1,
        };
        share.add_weight(*passed, weight);
    }
    share
}

struct Spread {
    mean: f64,
    min: f64,
    max: f64,
    n: usize,
}

fn spread(values: &[f64]) -> Option<Spread> {
    (!values.is_empty()).then(|| Spread {
        mean: values.iter().sum::<f64>() / values.len() as f64,
        min: values.iter().copied().fold(f64::INFINITY, f64::min),
        max: values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        n: values.len(),
    })
}

impl Spread {
    fn text(&self) -> String {
        format!(
            "{:.1} % ({:.1}–{:.1}), n={}",
            self.mean, self.min, self.max, self.n
        )
    }

    fn json(&self) -> Value {
        json!({"mean": self.mean, "min": self.min, "max": self.max, "n": self.n})
    }
}

fn header(out: &mut String, first: &str, columns: &[String]) {
    let _ = writeln!(out, "| {first} | {} |", columns.join(" | "));
    let _ = writeln!(out, "| --- |{}", " --- |".repeat(columns.len()));
}

fn runs_of<'a, 'b>(
    finished: &'b [Finished<'a>],
    variant: &'b str,
) -> impl Iterator<Item = &'b Finished<'a>> {
    finished.iter().filter(move |f| f.variant == variant)
}

/// Mean and range over the runs, over all tasks and per task, in percent.
pub fn over_runs(
    out: &mut String,
    finished: &[Finished],
    tasks: &[TaskRef],
    variants: &[&'static str],
) -> Value {
    out.push_str("## Spread over the runs\n\nMean, range and number of runs. A run stands for all tasks once; it counts only if every task is finished in it. Runs marked `*` are incomplete and left out of the mean. One run has no spread.\n\n");
    let last = finished.iter().map(|f| f.record.run).max().unwrap_or(0);
    let mut values = BTreeMap::new();
    for (measure, title) in MEASURES {
        let _ = writeln!(out, "All tasks, {title}:\n");
        let mut columns = vec!["Mean (range)".to_string()];
        columns.extend((1..=last).map(|run| format!("Run {run}")));
        header(out, "Variant", &columns);
        let mut of_measure = BTreeMap::new();
        for variant in variants {
            let mut complete = Vec::new();
            let mut cells = Vec::new();
            for number in 1..=last {
                let runs: Vec<&Finished> = runs_of(finished, variant)
                    .filter(|f| f.record.run == number)
                    .collect();
                let mut sum = Share::default();
                for run in &runs {
                    sum.join(share(run, measure));
                }
                cells.push(match sum.percent() {
                    None => "–".to_string(),
                    Some(percent) if runs.len() == tasks.len() => {
                        complete.push(percent);
                        format!("{percent:.1} %")
                    }
                    Some(percent) => format!("{percent:.1} % *"),
                });
            }
            let spread = spread(&complete);
            let _ = writeln!(
                out,
                "| {variant} | {} | {} |",
                spread.as_ref().map_or("–".to_string(), Spread::text),
                cells.join(" | ")
            );
            of_measure.insert(*variant, spread.map(|s| s.json()));
        }
        let _ = writeln!(out, "\nPer task, {title}:\n");
        let names: Vec<String> = variants.iter().map(|v| v.to_string()).collect();
        header(out, "Task", &names);
        let mut per_task = Vec::new();
        for task in tasks {
            let _ = write!(out, "| {} |", task.label);
            let mut cells = BTreeMap::new();
            for variant in variants {
                let percents: Vec<f64> = runs_of(finished, variant)
                    .filter(|f| task.is(f))
                    .filter_map(|f| share(f, measure).percent())
                    .collect();
                let spread = spread(&percents);
                let _ = write!(
                    out,
                    " {} |",
                    spread.as_ref().map_or("–".to_string(), Spread::text)
                );
                cells.insert(*variant, spread.map(|s| s.json()));
            }
            out.push('\n');
            per_task.push(json!({"task": task.label, "variants": cells}));
        }
        out.push('\n');
        values.insert(*measure, json!({"all": of_measure, "tasks": per_task}));
    }
    json!(values)
}

/// Differences between two variants for the same task and run number.
pub fn paired(out: &mut String, finished: &[Finished], tasks: &[TaskRef]) -> Value {
    out.push_str("## Paired differences\n\nThe first variant minus the second for the same task and run number. A win is a pair in which the first one is ahead by that measure. Except for variants that start from the same run, equal run numbers have nothing in common but the task.\n\n");
    let mut found = Vec::new();
    let mut summary = Vec::new();
    for (first, second) in PAIRS {
        let mut pairs = Vec::new();
        for a in runs_of(finished, first) {
            if let Some(b) = runs_of(finished, second).find(|b| {
                b.record.run == a.record.run && b.bench == a.bench && b.task.id == a.task.id
            }) {
                pairs.push((a, b));
            }
        }
        if !pairs.is_empty() {
            let single = runs_of(finished, first).count() + runs_of(finished, second).count()
                - 2 * pairs.len();
            found.push((format!("{first} − {second}"), pairs, single));
        }
    }
    if found.is_empty() {
        out.push_str("No two of the compared variants have a finished run of the same task.\n\n");
        return json!(summary);
    }
    let columns: Vec<String> = [
        "Pairs",
        "Runs without a partner",
        "Requirements: mean difference",
        "wins / ties / losses",
        "Weighted share: mean difference",
        "wins / ties / losses",
    ]
    .map(str::to_string)
    .to_vec();
    header(out, "Comparison", &columns);
    for (name, pairs, single) in &found {
        let _ = write!(out, "| {name} | {} | {single} |", pairs.len());
        let mut row = json!({"comparison": name, "pairs": pairs.len(), "without_partner": single});
        for (measure, _) in MEASURES {
            let (mut wins, mut ties, mut losses, mut sum) = (0, 0, 0, 0.0);
            for (a, b) in pairs {
                let (a, b) = (share(a, measure), share(b, measure));
                match a.passed.cmp(&b.passed) {
                    std::cmp::Ordering::Greater => wins += 1,
                    std::cmp::Ordering::Equal => ties += 1,
                    std::cmp::Ordering::Less => losses += 1,
                }
                let difference = a.passed as f64 - b.passed as f64;
                sum += match *measure {
                    "weighted" => 100.0 * difference / a.of as f64,
                    _ => difference,
                };
            }
            let mean = sum / pairs.len() as f64;
            let _ = match *measure {
                "weighted" => write!(out, " {mean:+.1} points |"),
                _ => write!(out, " {mean:+.2} |"),
            };
            let _ = write!(out, " {wins} / {ties} / {losses} |");
            row[*measure] =
                json!({"mean_difference": mean, "wins": wins, "ties": ties, "losses": losses});
        }
        out.push('\n');
        summary.push(row);
    }

    out.push_str("\nDifference in requirements passed, pair by pair:\n\n");
    let names: Vec<String> = found.iter().map(|(name, ..)| name.clone()).collect();
    header(out, "Task", &names);
    for task in tasks {
        let _ = write!(out, "| {} |", task.label);
        for (_, pairs, _) in &found {
            let cells: Vec<String> = pairs
                .iter()
                .filter(|(a, _)| task.is(a))
                .map(|(a, b)| {
                    let difference = share(a, "requirements").passed as i64
                        - share(b, "requirements").passed as i64;
                    format!("run {}: {difference:+}", a.record.run)
                })
                .collect();
            let cells = if cells.is_empty() {
                "–".to_string()
            } else {
                cells.join(", ")
            };
            let _ = write!(out, " {cells} |");
        }
        out.push('\n');
    }
    out.push('\n');
    json!(summary)
}
