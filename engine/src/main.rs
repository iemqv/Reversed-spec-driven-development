mod agent;
mod analysis;
mod bench;
mod blind;
mod collect;
mod config;
mod freeze;
mod import;
mod llm;
mod mark;
mod offline;
mod reference;
mod report;
mod score;
mod sections;
mod task;
mod util;
mod variant;
mod worktree;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use clap::{Parser, Subcommand};

use config::{Config, Layout};

#[derive(Parser)]
#[command(name = "rsdd-eval", version, about = "Evaluation engine for RSDD")]
struct Cli {
    #[arg(long, env = variant::ROOT_ENV, global = true, help = "Evaluation root")]
    root: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Record the frozen setup in freeze.json")]
    Freeze,
    #[command(
        about = "Start a task from a repository, a base commit, the task text and the reference list"
    )]
    Init {
        task_id: String,
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        base: String,
        #[arg(long)]
        task: PathBuf,
        #[arg(long)]
        reference: PathBuf,
    },
    #[command(about = "Run one variant of a task in its own worktree")]
    Run {
        task_id: String,
        variant: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Run a variant that is not next in the recorded order; recorded"
        )]
        out_of_order: bool,
        #[arg(
            long,
            help = "Run a failed or interrupted variant again as a new attempt; the old attempt is kept"
        )]
        retry: bool,
        #[arg(
            long = "continue",
            conflicts_with = "abort",
            help = "Go on with a run that waits for the human; recorded"
        )]
        continue_run: bool,
        #[arg(
            long,
            help = "Stop a run that waits for the human; recorded, it can be retried"
        )]
        abort: bool,
    },
    #[command(about = "Build transcript.jsonl and questions.json from a variant's raw outputs")]
    Collect {
        task_id: String,
        variant: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Run the LLM step again as a new attempt; the old attempt is kept"
        )]
        rerun: bool,
    },
    #[command(about = "Rewrite, group and publish the questions of a task for blind marking")]
    Blind {
        #[command(subcommand)]
        action: BlindCommand,
    },
    #[command(about = "Mark each blind question important or not important, or lock the marks")]
    Mark {
        task_id: String,
        #[arg(long, help = "Validate marks.md, record its hash and lock it")]
        lock: bool,
        #[arg(
            long,
            help = "Mark before 24 hours have passed since the last recorded answer; recorded"
        )]
        no_wait: bool,
    },
    #[command(
        about = "Propose matches between the reference list and the blind questions (LLM step)"
    )]
    Match {
        task_id: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Run the step again as a new attempt; old attempts are kept"
        )]
        rerun: bool,
    },
    #[command(
        about = "Propose, for each reference item RSDD did not cover, whether its code decided it silently (LLM step)"
    )]
    Silent {
        task_id: String,
        #[arg(
            long,
            help = "Use matching.proposed.json unreviewed if there is no matching.json"
        )]
        accept_proposal: bool,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Run the step again as a new attempt; old attempts are kept"
        )]
        rerun: bool,
    },
    #[command(about = "Score the task and write scoring.json and report.md; runs no LLM")]
    Report {
        task_id: String,
        #[arg(
            long,
            help = "Use matching.proposed.json and silent.proposed.json unreviewed where there is no corrected copy"
        )]
        accept_proposals: bool,
    },
    #[command(about = "Summarise the reported tasks into summary.md and summary.json")]
    Aggregate { task_ids: Vec<String> },
    #[command(about = "Remove the worktrees and staging of a task after its report")]
    Clean { task_id: String },
    #[command(about = "Import a task that was run by hand, with its blind view, key and marks")]
    Import {
        task_id: String,
        #[arg(
            long,
            help = "Directory with grill.md, control.md, rsdd.md, blind.md, marks.md, key.json, my-list.md, rsdd.diff and task.md"
        )]
        from: PathBuf,
        #[arg(long, help = "Order in which the variants ran, e.g. G,R,K")]
        order: String,
        #[arg(long, help = "Task text, if it is not task.md in --from")]
        task: Option<PathBuf>,
        #[arg(long, help = "Model the hand run used")]
        model: Option<String>,
        #[arg(long, help = "Agent CLI the hand run used")]
        agent: Option<String>,
        #[arg(long, help = "Target repository, if it is available")]
        repo: Option<PathBuf>,
        #[arg(long, help = "Base commit of the hand run")]
        base: Option<String>,
    },
    #[command(about = "Show the step state of a task and the next command")]
    Status { task_id: String },
    #[command(
        about = "Re-run reviewer versions on stored diffs and match their output to reference lists; needs no evaluation root"
    )]
    Offline {
        #[arg(
            long,
            help = "Directory with tasks/<id>/task.md and tasks/<id>/rsdd.diff"
        )]
        inputs: PathBuf,
        #[arg(
            long,
            help = "Directory with <id>.md reference lists; without it only reviews run"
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
            default_value = "rsdd-reviewer-v1",
            help = "Git ref that holds reviewer v1"
        )]
        v1_ref: String,
        #[arg(
            long,
            value_delimiter = ',',
            default_value = "v1,v2",
            help = "v1 is read from --v1-ref, any other name from the working tree"
        )]
        versions: Vec<String>,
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
    },
    #[command(
        about = "Diagnostic: list open decisions from the task text alone and match them to reference lists; needs no evaluation root"
    )]
    OfflineTaskOnly(offline::RunArgs),
    #[command(
        about = "Run the second-pass reviewer on stored diffs and finished offline-task-only lists, and match its output to reference lists; needs no evaluation root"
    )]
    OfflineTwoPass(offline::two_pass::Args),
    #[command(
        about = "Run the variants on a synthetic benchmark with a simulated owner and score them with hidden tests; needs no evaluation root"
    )]
    Bench(bench::Args),
}

#[derive(Subcommand)]
enum BlindCommand {
    #[command(
        about = "Rewrite every source question into the blind format, one fresh session each"
    )]
    Normalize {
        task_id: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Rewrite every question again as new attempts; old attempts are kept"
        )]
        rerun: bool,
    },
    #[command(about = "Propose groups of questions that ask about the same decision")]
    Group {
        task_id: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Run the step again as a new attempt; old attempts are kept"
        )]
        rerun: bool,
    },
    #[command(
        about = "Word each merged group, then shuffle, number and write blind.md, marks.md and the sealed key"
    )]
    Publish {
        task_id: String,
        #[arg(
            long,
            help = "Use groups.proposed.json unreviewed instead of groups.json"
        )]
        accept_proposal: bool,
        #[arg(long)]
        agent: Option<String>,
        #[arg(
            long,
            help = "Word every merged group again as new attempts; old attempts are kept"
        )]
        rerun: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<()> {
    if let Command::Offline {
        inputs,
        reference,
        out,
        rsdd_repo,
        v1_ref,
        versions,
        tasks,
        runs,
        jobs,
        model,
        effort,
        agent,
        provider,
        bin,
        report_only,
    } = cli.command
    {
        return offline::run(offline::Options {
            inputs,
            reference,
            out,
            rsdd_repo,
            v1_ref,
            versions,
            tasks,
            runs,
            jobs,
            model,
            effort,
            agent,
            provider,
            bin,
            report_only,
        });
    }
    if let Command::OfflineTaskOnly(options) = cli.command {
        return offline::task_only::run(options);
    }
    if let Command::OfflineTwoPass(args) = cli.command {
        return offline::two_pass::run(args);
    }
    if let Command::Bench(args) = cli.command {
        return bench::run(args);
    }
    let Some(root) = cli.root else {
        anyhow::bail!(
            "no evaluation root: pass --root or set {}",
            variant::ROOT_ENV
        );
    };
    let layout = Layout::open(&root)?;
    match cli.command {
        Command::Freeze => {
            let config = Config::load(&layout.root)?;
            let frozen = freeze::freeze(&layout, &config)?;
            println!(
                "frozen: RSDD {} , {} files, agent {} {}, model {}",
                frozen.rsdd_commit,
                frozen.files.len(),
                frozen.agent.name,
                frozen.agent.version,
                frozen.model
            );
            if !frozen.rsdd_dirty.is_empty() {
                println!(
                    "warning: frozen files differ from the RSDD commit: {}",
                    frozen.rsdd_dirty.join(", ")
                );
            }
        }
        Command::Init {
            task_id,
            repo,
            base,
            task,
            reference,
        } => {
            let frozen = freeze::load(&layout)?;
            let manifest = task::init(
                &layout,
                &frozen,
                task::InitArgs {
                    id: &task_id,
                    repo: &repo,
                    base: &base,
                    task: &task,
                    reference: &reference,
                },
            )?;
            println!(
                "task {} (index {}) at base {}; order {}",
                manifest.id,
                manifest.index,
                manifest.source.base_text(),
                manifest.variant_order.join(" ")
            );
        }
        Command::Run {
            task_id,
            variant: name,
            agent,
            out_of_order,
            retry,
            continue_run,
            abort,
        } => {
            let human = match (continue_run, abort) {
                (true, _) => Some(variant::HumanChoice::Continue),
                (_, true) => Some(variant::HumanChoice::Abort),
                _ => None,
            };
            let config = Config::load(&layout.root)?;
            let run = variant::run(
                &layout,
                &config,
                variant::RunOptions {
                    task: &task_id,
                    variant: &name,
                    agent: agent.as_deref(),
                    out_of_order,
                    retry,
                    human,
                },
            )?;
            println!("{} {}: {}", run.task, run.variant, run.state.describe());
            for violation in &run.violations {
                println!("violation: {violation}");
            }
            if let Some(pending) = &run.pending {
                println!("waiting for the human: {}", pending.kind);
                for detail in &pending.details {
                    println!("  {detail}");
                }
                println!(
                    "decide, then run: rsdd-eval run {} {} --continue (or --abort)",
                    run.task, run.variant
                );
            }
            if run.state == task::RunState::Failed {
                let reason = run
                    .failure
                    .clone()
                    .unwrap_or_else(|| "the agent session reported an error".to_string());
                anyhow::bail!(
                    "{reason}; see {}/run.json",
                    task::attempt_dir(&run.variant, run.attempt)
                );
            }
        }
        Command::Collect {
            task_id,
            variant: name,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let file = collect::collect(
                &layout,
                &config,
                collect::CollectOptions {
                    task: &task_id,
                    variant: &name,
                    agent: agent.as_deref(),
                    rerun,
                },
            )?;
            println!(
                "{} {}: collected from {} into {}/{}",
                file.task,
                file.variant,
                file.run,
                file.run,
                task::QUESTIONS
            );
        }
        Command::Blind { action } => blind_command(&layout, action)?,
        Command::Mark {
            task_id,
            lock,
            no_wait,
        } => {
            let opts = mark::MarkOptions {
                task: &task_id,
                no_wait,
            };
            if lock {
                let locked = mark::lock(&layout, opts)?;
                println!(
                    "{task_id}: marks locked, {} questions, {} important, {} not important",
                    locked.questions, locked.important, locked.not_important
                );
            } else {
                let stdin = std::io::stdin();
                let mut input = stdin.lock();
                let mut output = std::io::stdout();
                let summary = mark::mark(&layout, opts, &mut input, &mut output)?;
                println!(
                    "{task_id}: {} marked now, {} of {} marked",
                    summary.marked_now, summary.marked, summary.total
                );
                if summary.marked == summary.total {
                    println!(
                        "check {}, then run: rsdd-eval mark {task_id} --lock",
                        blind::MARKS
                    );
                }
            }
        }
        Command::Match {
            task_id,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let summary = analysis::run_match(
                &layout,
                &config,
                analysis::StepOptions {
                    task: &task_id,
                    agent: agent.as_deref(),
                    rerun,
                    accept_proposal: false,
                },
            )?;
            println!(
                "{task_id}: {} proposed matches, {} under the strict reading ({}{}) in {}",
                summary.matches,
                summary.strict,
                summary.attempt,
                if summary.reused { ", kept" } else { "" },
                score::MATCHING_PROPOSED
            );
            println!(
                "next: copy {} to {} and correct it, then rsdd-eval silent {task_id} (or --accept-proposal)",
                score::MATCHING_PROPOSED,
                score::MATCHING
            );
        }
        Command::Silent {
            task_id,
            accept_proposal,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let summary = analysis::run_silent(
                &layout,
                &config,
                analysis::StepOptions {
                    task: &task_id,
                    agent: agent.as_deref(),
                    rerun,
                    accept_proposal,
                },
            )?;
            match &summary.attempt {
                Some(attempt) => println!(
                    "{task_id}: verdicts for {} reference items RSDD did not cover ({attempt}{}, matching from {}{}) in {}",
                    summary.items,
                    if summary.reused { ", kept" } else { "" },
                    summary.matching_file,
                    if summary.worktree {
                        ", with the rsdd worktree"
                    } else {
                        ", diff only"
                    },
                    score::SILENT_PROPOSED
                ),
                None => println!(
                    "{task_id}: RSDD covered every reference item under the strict reading; nothing to analyse ({})",
                    score::SILENT_PROPOSED
                ),
            }
            println!(
                "next: copy {} to {} and correct it, then rsdd-eval report {task_id} (or --accept-proposals)",
                score::SILENT_PROPOSED,
                score::SILENT
            );
        }
        Command::Report {
            task_id,
            accept_proposals,
        } => {
            let (scoring, _) = report::score(
                &layout,
                report::ReportOptions {
                    task: &task_id,
                    accept_proposals,
                },
            )?;
            for p in &scoring.primary {
                println!(
                    "{task_id} {}: asked {}, important {}, share {}",
                    report::display_name(&p.variant),
                    p.asked,
                    p.important,
                    score::share_text(p.share_percent)
                );
            }
            println!("{task_id}: wrote {} and {}", score::SCORING, score::REPORT);
        }
        Command::Aggregate { task_ids } => {
            let summary = report::aggregate(&layout, &task_ids)?;
            println!(
                "{} tasks summarised into {} and {}",
                summary.tasks.len(),
                report::SUMMARY_MD,
                report::SUMMARY_JSON
            );
            for criterion in &summary.criteria {
                println!(
                    "{}: {} ({})",
                    criterion.name, criterion.state, criterion.value
                );
            }
        }
        Command::Clean { task_id } => {
            let record = task::clean(&layout, &task_id)?;
            println!("{task_id}: removed {} paths", record.removed.len());
            for path in &record.removed {
                println!("  {path}");
            }
        }
        Command::Import {
            task_id,
            from,
            order,
            task,
            model,
            agent,
            repo,
            base,
        } => {
            let summary = import::import(
                &layout,
                import::ImportArgs {
                    id: &task_id,
                    from: &from,
                    order: &order,
                    task: task.as_deref(),
                    model: model.as_deref(),
                    agent: agent.as_deref(),
                    repo: repo.as_deref(),
                    base: base.as_deref(),
                },
            )?;
            println!(
                "task {task_id} (index {}) imported: {} source questions, {} blind questions, {} marked important; marks locked",
                summary.index, summary.sources, summary.blind, summary.important
            );
            for note in &summary.notes {
                println!("note: {note}");
            }
            println!("next: rsdd-eval match {task_id}");
        }
        Command::Offline { .. }
        | Command::OfflineTaskOnly(_)
        | Command::OfflineTwoPass(_)
        | Command::Bench(_) => {
            unreachable!("handled before the root is opened")
        }
        Command::Status { task_id } => {
            let manifest = task::Manifest::load(&layout, &task_id)?;
            print!("{}", task::status(&layout, &manifest));
        }
    }
    Ok(())
}

fn blind_command(layout: &Layout, action: BlindCommand) -> Result<()> {
    match action {
        BlindCommand::Normalize {
            task_id,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let summary = blind::normalize(
                layout,
                &config,
                blind::StepOptions {
                    task: &task_id,
                    agent: agent.as_deref(),
                    rerun,
                },
            )?;
            println!(
                "{task_id}: {} questions normalised ({} new sessions, {} kept) into {}",
                summary.total,
                summary.ran,
                summary.reused,
                blind::NORMALIZED
            );
        }
        BlindCommand::Group {
            task_id,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let summary = blind::group(
                layout,
                &config,
                blind::StepOptions {
                    task: &task_id,
                    agent: agent.as_deref(),
                    rerun,
                },
            )?;
            println!(
                "{task_id}: {} questions in {} proposed groups, {} with more than one question ({}{}) in {}",
                summary.questions,
                summary.groups,
                summary.merged,
                summary.attempt,
                if summary.reused { ", kept" } else { "" },
                blind::PROPOSED
            );
            println!(
                "next: copy {} to {} and correct the groups, then rsdd-eval blind publish {task_id} (or --accept-proposal)",
                blind::PROPOSED,
                blind::GROUPS
            );
        }
        BlindCommand::Publish {
            task_id,
            accept_proposal,
            agent,
            rerun,
        } => {
            let config = Config::load(&layout.root)?;
            let summary = blind::publish(
                layout,
                &config,
                blind::PublishOptions {
                    task: &task_id,
                    accept_proposal,
                    agent: agent.as_deref(),
                    rerun,
                },
            )?;
            println!(
                "{task_id}: merged groups worded ({} new sessions, {} kept)",
                summary.merge_ran, summary.merge_reused
            );
            println!(
                "{task_id}: {} blind questions from {} source questions, groups from the {}; mark them in {} or with rsdd-eval mark {task_id}",
                summary.questions,
                summary.sources,
                if summary.groups_from == "human" {
                    "human's groups.json"
                } else {
                    "unreviewed proposal"
                },
                blind::MARKS
            );
        }
    }
    Ok(())
}
