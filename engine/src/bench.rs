//! Synthetic benchmark with a simulated owner (`rsdd-eval bench`).
//!
//! Every variant works in its own clone of the benchmark repository. A
//! separate owner session answers its questions from the task's hidden intent.
//! Hidden tests score the final repository. As in `rsdd-eval offline`, the
//! output directory records its own setup and finished runs are kept.

mod audit;
mod limit;
mod list;
mod owner;
mod report;
mod score;
mod stats;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::agent::{self, AgentCli, AgentEnv};
use crate::config::{AgentSettings, Layout};
use crate::offline::keep_or_run;
use crate::sections::{Block, decision_section};
use crate::util::{
    TOOL_VERSION, canonical_dir, git, now, read_json, sha256_bytes, validate_id, write_json,
};
use crate::variant::rsdd::{
    CODER_BRIEF, MAX_QUESTIONS, NO_PROTECTED_FILES, REVIEWER_BRIEF, added_comments, resume_prompt,
    review_violations_within,
};
use crate::variant::{
    Mode, SessionPlan, SessionRun, brief_body, control, execute_session, fresh_staging, grill,
    path_text, render,
};
use crate::worktree;
use limit::Unanswered;
use list::Timing;
use owner::{Answer, Question};
use score::Score;

const SETUP_FILE: &str = "bench.json";
const RUN_FILE: &str = "run.json";
const SCORE_FILE: &str = "score.json";
const FINAL_DIR: &str = "final";
const FINAL_DIFF: &str = "final.diff";
const FIXER_BRIEF: &str = "skills/rsdd/agents/fixer.md";
const OWNER_PROMPT: &str = "eval/bench/owner.md";
const SPEC_PROMPT: &str = "eval/bench/spec.md";
const DIRECT: &str = "direct";
const RSDD: &str = "rsdd";
const CONTROL: &str = "control";
const HYBRID: &str = "hybrid";
const SDD_CAPPED: &str = "sdd-capped";
const SDD: &str = "sdd";
const RSDD_LIST: &str = "rsdd-list";
const CONTROL_LIST: &str = "control-list";
const SDD_REVIEW: &str = "sdd-review";
const CONTROL_REVIEW: &str = "control-review";
const VARIANTS: &[&str] = &[
    DIRECT,
    RSDD,
    RSDD_LIST,
    CONTROL,
    CONTROL_LIST,
    CONTROL_REVIEW,
    HYBRID,
    SDD_CAPPED,
    SDD_REVIEW,
    SDD,
];
/// Run one after the other, because some start from another's result.
const CHAINS: &[&[&str]] = &[
    &[DIRECT, RSDD, RSDD_LIST],
    &[CONTROL],
    &[CONTROL_LIST, CONTROL_REVIEW],
    &[HYBRID],
    &[SDD_CAPPED, SDD_REVIEW],
    &[SDD],
];

/// The variant whose finished run of the same task and number is the start.
fn starts_from(variant: &str) -> Option<&'static str> {
    match variant {
        RSDD | RSDD_LIST => Some(DIRECT),
        SDD_REVIEW => Some(SDD_CAPPED),
        CONTROL_REVIEW => Some(CONTROL_LIST),
        _ => None,
    }
}

/// SKILL.md, step 6.
const FIXER_ROUNDS: usize = 2;

const OWNER_NEXT: &str = "The developer's next message is in `{{QUESTIONS_FILE}}`. Answer it by the same rules and return the same JSON, with the questions of this message numbered from 1.\n";
const CONTROL_HEADER: &str = "# Answers to questions about this task\n\nThe human who wrote the task answered these questions before the work started. The answers are part of the task.\n\n";
const SDD_HEADER: &str = "# Specification\n\nThis specification comes from an interview with the human who wrote the task. It is part of the task.\n\n";
const FIXER_CONTINUE: &str = "The human answered your question. The answer is now the last decision in the spec, `{{SPEC_FILE}}`. Continue from where you stopped, by the rules of your brief.\n";
/// What the coder and the fixer can use here, the same for every variant.
const TOOLS_NOTE: &str = "\n\n## Tools in this session\n\nNobody can approve a tool call here, and a call that would need approval is refused. Read and edit files with the file tools. The only shell commands you may count on are single commands that start with `python3`, run from the repository root, which is already the working directory: no `cd`, no pipes and no chaining. Use `python3 -m unittest` to run the tests, and a short `python3 -c` script to list or search files. `git` is not available. If a call is refused, go on another way; it is not a reason to stop.\n";

/// Fixed texts outside the prompt files, hashed into the setup.
const TEXTS: &[(&str, &str)] = &[
    ("owner-next", OWNER_NEXT),
    ("control-header", CONTROL_HEADER),
    ("tools-note", TOOLS_NOTE),
    ("sdd-header", SDD_HEADER),
    ("fixer-continue", FIXER_CONTINUE),
    ("limit-interview", limit::INTERVIEW),
    ("limit-used-up", limit::USED_UP),
    ("limit-no-answer", limit::NO_ANSWER),
    ("hybrid-reviewer-note", limit::REVIEWER_NOTE),
    ("list-intro-before", list::INTRO_BEFORE),
    ("list-intro-after", list::INTRO_AFTER),
    ("list-stands", list::STANDS),
    ("list-send-back", list::SEND_BACK),
];

#[derive(clap::Args)]
pub struct Args {
    #[arg(
        long,
        required = true,
        help = "Benchmark directory with repo/, intent/project.md and tasks/; give it again for a joint report over several"
    )]
    bench: Vec<PathBuf>,
    #[arg(
        long,
        help = "Output directory, outside the benchmarks and the RSDD repository. With several benchmarks, each has its own output directory in it, named after the benchmark directory, and the joint report is next to them"
    )]
    out: PathBuf,
    #[arg(
        long,
        help = "RSDD repository (default: the one this engine is built from)"
    )]
    rsdd_repo: Option<PathBuf>,
    #[arg(
        long,
        help = "Checkout of the skills repository with grill-me and grilling; needed by sdd and sdd-capped"
    )]
    grill_skills: Option<PathBuf>,
    #[arg(long, value_delimiter = ',', help = "Task ids (default: all)")]
    tasks: Vec<String>,
    #[arg(
        long,
        value_delimiter = ',',
        help = "Of direct, rsdd, rsdd-list, control, control-list, control-review, hybrid, sdd-capped, sdd-review and sdd (default: direct,rsdd,control,sdd). rsdd and rsdd-list start from direct, so they always bring direct along. sdd-review starts from sdd-capped and control-review from control-list, which must be finished or given too. The report also covers what earlier calls left in the output directory; with --report-only it covers all of that, or only the variants given here"
    )]
    variants: Vec<String>,
    #[arg(
        long,
        default_value_t = 1,
        help = "Runs per task for these variants; call again for other variants with another number"
    )]
    runs: u32,
    #[arg(
        long,
        default_value_t = MAX_QUESTIONS,
        help = "Most questions the human answers per task and run, in every variant except sdd; a list of decisions counts as one, and sdd-review and control-review have this limit for their message after the code alone"
    )]
    question_limit: usize,
    #[arg(long, default_value_t = 1, help = "Variants run in parallel")]
    jobs: usize,
    #[arg(long, help = "Required for a new output directory")]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    #[arg(
        long,
        default_value_t = 40,
        help = "Most owner replies in one sdd interview"
    )]
    max_turns: usize,
    #[arg(long, default_value_t = 120, help = "Seconds for one test suite")]
    test_timeout: u64,
    #[arg(long, help = "Claude Code binary (default: claude)")]
    bin: Option<String>,
    #[arg(
        long,
        help = "Rebuild the report from scored runs; start no session and no test"
    )]
    report_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Setup {
    schema: u32,
    created_at: String,
    tool_version: String,
    rsdd_commit: String,
    model: String,
    effort: Option<String>,
    agent: String,
    agent_version: String,
    max_turns: usize,
    test_timeout: u64,
    /// Not in output directories from before the limit was enforced.
    #[serde(default)]
    question_limit: Option<usize>,
    /// The benchmark repository's commit.
    base: String,
    grill_skills: Option<String>,
    /// Prompts, fixed texts, the owner's project file and the tasks.
    sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Requirement {
    #[serde(default)]
    title: String,
    class: String,
    naive_passes: bool,
    #[serde(default = "one")]
    weight: usize,
}

fn one() -> usize {
    1
}

pub struct Task {
    id: String,
    dir: PathBuf,
    requirements: BTreeMap<String, Requirement>,
    hidden_tests: PathBuf,
    test_names: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionRow {
    name: String,
    role: String,
    id: String,
    seconds: f64,
    /// Of this call alone, also when it resumed a session.
    cost_usd: Option<f64>,
    /// Tool calls the CLI refused.
    refused_calls: usize,
    is_error: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Asked {
    round: usize,
    text: Option<String>,
    #[serde(flatten)]
    answer: Answer,
    /// For the item that is a list of decisions: its number of lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    list_lines: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Flag {
    session: String,
    #[serde(flatten)]
    finding: audit::Finding,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RunRecord {
    schema: u32,
    task: String,
    variant: String,
    run: u32,
    state: String,
    error: Option<String>,
    /// Broken rules and other things a reader of the scores should know.
    notes: Vec<String>,
    questions: Vec<Asked>,
    /// Questions beyond the limit, which the human never answered.
    #[serde(default)]
    unanswered: Vec<Unanswered>,
    #[serde(default)]
    coder_changed_nothing: bool,
    /// Owner replies in the sdd interview.
    interview_turns: usize,
    turn_cap_hit: bool,
    sessions: Vec<SessionRow>,
    audit: Vec<Flag>,
    diff_sha256: Option<String>,
    started_at: String,
    ended_at: String,
}

struct Bench {
    /// The name of the benchmark directory.
    name: String,
    layout: Layout,
    repo: PathBuf,
    project: Vec<u8>,
    tasks: Vec<Task>,
    settings: AgentSettings,
    setup: Setup,
    /// What changed since the runs; only a report may go on in spite of it.
    changed: Vec<String>,
    prompts: BTreeMap<String, String>,
    skills: Vec<PathBuf>,
    deny: Vec<PathBuf>,
    /// For the audit: the denied paths and every other session's files.
    forbidden: Vec<PathBuf>,
    home: PathBuf,
}

pub fn run(args: Args) -> Result<()> {
    if let Some(unknown) = args
        .variants
        .iter()
        .find(|v| !VARIANTS.contains(&v.as_str()))
    {
        bail!(
            "unknown variant `{unknown}`; known: {}",
            VARIANTS.join(", ")
        );
    }
    let chosen: Vec<&str> = match args.variants.as_slice() {
        [] if args.report_only => Vec::new(),
        [] => vec![DIRECT, RSDD, CONTROL, SDD],
        given => given.iter().map(String::as_str).collect(),
    };
    let variants: Vec<&'static str> = VARIANTS
        .iter()
        .copied()
        .filter(|v| {
            let brings_direct = chosen.contains(&RSDD) || chosen.contains(&RSDD_LIST);
            chosen.contains(v) || (*v == DIRECT && brings_direct)
        })
        .collect();
    if args.question_limit == 0 {
        bail!("--question-limit must be at least 1");
    }
    if variants.contains(&HYBRID) && args.question_limit <= limit::HYBRID_BEFORE {
        bail!(
            "hybrid may ask {} questions before the code and needs a --question-limit above that",
            limit::HYBRID_BEFORE
        );
    }
    if args.question_limit < 2
        && [RSDD_LIST, CONTROL_LIST, CONTROL_REVIEW, SDD_REVIEW]
            .iter()
            .any(|v| variants.contains(v))
    {
        bail!("the list counts as one question, so its variants need a --question-limit of 2");
    }
    let benches = open_all(&args, &variants)?;
    for review in [SDD_REVIEW, CONTROL_REVIEW] {
        let base = starts_from(review).expect("a review has a start");
        if !args.report_only && variants.contains(&review) && !variants.contains(&base) {
            require_finished(&benches, review, base, args.runs)?;
        }
    }

    if !args.report_only {
        for bench in &benches {
            score_baselines(bench)?;
        }
        // Run 1 of every task and variant first, so that drift over time does
        // not fall on one variant.
        let mut queue = VecDeque::new();
        for run in 1..=args.runs {
            for bench in &benches {
                for task in &bench.tasks {
                    for chain in CHAINS {
                        let chain: Vec<&str> = chain
                            .iter()
                            .copied()
                            .filter(|v| variants.contains(v))
                            .collect();
                        if !chain.is_empty() {
                            queue.push_back((bench, task, run, chain));
                        }
                    }
                }
            }
        }
        let queue = Mutex::new(queue);
        std::thread::scope(|scope| {
            for _ in 0..args.jobs.max(1) {
                scope.spawn(|| {
                    loop {
                        let next = queue.lock().expect("queue").pop_front();
                        let Some((bench, task, run, chain)) = next else {
                            break;
                        };
                        let mut failed = Vec::new();
                        for variant in chain {
                            if starts_from(variant).is_some_and(|base| failed.contains(&base)) {
                                continue;
                            }
                            let label = if benches.len() > 1 {
                                format!("{} {} {variant} run {run}", bench.name, task.id)
                            } else {
                                format!("{} {variant} run {run}", task.id)
                            };
                            match process(bench, task, variant, run) {
                                Ok((note, true)) => eprintln!("{label}: {note}"),
                                Ok((note, false)) => {
                                    eprintln!("{label}: {note}");
                                    failed.push(variant);
                                }
                                Err(error) => {
                                    eprintln!("{label}: error: {error:#}");
                                    failed.push(variant);
                                }
                            }
                        }
                    }
                });
            }
        });
    }
    let request = report::Request {
        variants: &variants,
        runs: args.runs,
        report_only: args.report_only,
    };
    for bench in &benches {
        write_report(&bench.layout.root, &[bench], &request)?;
    }
    if benches.len() > 1 {
        let all: Vec<&Bench> = benches.iter().collect();
        write_report(&args.out, &all, &request)?;
    }
    println!("{}", args.out.canonicalize()?.join("report.md").display());
    Ok(())
}

/// Before any session starts, so that a missing start costs nothing.
fn require_finished(benches: &[Bench], review: &str, variant: &str, runs: u32) -> Result<()> {
    let mut missing = Vec::new();
    for bench in benches {
        for task in &bench.tasks {
            for run in 1..=runs {
                let dir = run_dir(&bench.layout.root, &task.id, variant, run);
                let record: Option<RunRecord> = read_json(&dir.join(RUN_FILE)).ok();
                if record.is_none_or(|r| r.state != "done") {
                    missing.push(format!("{} run {run}", task.id));
                }
            }
        }
    }
    if !missing.is_empty() {
        bail!(
            "{review} starts from finished {variant} runs, and these are missing or not finished: {}; add {variant} to --variants",
            missing.join(", ")
        );
    }
    Ok(())
}

fn write_report(dir: &Path, benches: &[&Bench], request: &report::Request) -> Result<()> {
    let (text, summary) = report::build(benches, request)?;
    fs::write(dir.join("report.md"), text)?;
    write_json(&dir.join("summary.json"), &summary)
}

/// One output directory per benchmark: `--out` itself for a single one,
/// directories in it for several.
fn open_all(args: &Args, variants: &[&str]) -> Result<Vec<Bench>> {
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    for path in &args.bench {
        let dir = canonical_dir(path, "benchmark directory")?;
        let name = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if dirs.iter().any(|(known, _)| *known == name) {
            bail!("two benchmark directories are named `{name}`");
        }
        dirs.push((name, dir));
    }
    let several = dirs.len() > 1;
    if several {
        for (name, _) in &dirs {
            validate_id(name, "benchmark directory name")?;
        }
        if args.out.join(SETUP_FILE).exists() {
            bail!(
                "{} is the output directory of a single benchmark",
                args.out.display()
            );
        }
    } else if !args.out.join(SETUP_FILE).exists()
        && fs::read_dir(&args.out).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().join(SETUP_FILE).exists())
        })
    {
        bail!(
            "{} holds the output directories of several benchmarks; give all of them, or the directory of this one",
            args.out.display()
        );
    }
    for id in &args.tasks {
        if !dirs
            .iter()
            .any(|(_, dir)| dir.join("tasks").join(id).is_dir())
        {
            bail!("no benchmark has a task `{id}`");
        }
    }
    let all: Vec<PathBuf> = dirs.iter().map(|(_, dir)| dir.clone()).collect();
    let mut benches = Vec::new();
    for (name, dir) in dirs {
        let ids = if args.tasks.is_empty() {
            dirs_in(&dir.join("tasks"))?
        } else {
            let mut ids = args.tasks.clone();
            ids.retain(|id| dir.join("tasks").join(id).is_dir());
            ids
        };
        if ids.is_empty() {
            bail!("{} has none of the given tasks", dir.display());
        }
        let out = if several {
            args.out.join(&name)
        } else {
            args.out.clone()
        };
        benches.push(open(args, variants, name, dir, &out, ids, &all)?);
    }
    Ok(benches)
}

fn open(
    args: &Args,
    variants: &[&str],
    name: String,
    dir: PathBuf,
    out: &Path,
    ids: Vec<String>,
    all_dirs: &[PathBuf],
) -> Result<Bench> {
    let rsdd_repo = canonical_dir(
        &args
            .rsdd_repo
            .clone()
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("..")),
        "RSDD repository",
    )?;
    if args.report_only && !out.join(SETUP_FILE).exists() {
        bail!(
            "{} does not exist; nothing to report",
            out.join(SETUP_FILE).display()
        );
    }
    fs::create_dir_all(out).with_context(|| format!("cannot create {}", out.display()))?;
    let layout = Layout::open(out)?;
    layout.refuse_root_inside(&rsdd_repo, "RSDD repository")?;
    for dir in all_dirs {
        layout.refuse_root_inside(dir, "benchmark directory")?;
    }

    let repo = canonical_dir(&dir.join("repo"), "benchmark repository")?;
    let dirty = git(&repo, &["--no-optional-locks", "status", "--porcelain"])?;
    if !dirty.is_empty() {
        bail!("{} has uncommitted changes", repo.display());
    }
    let base = git(&repo, &["rev-parse", "HEAD"])?;
    let project_path = dir.join("intent/project.md");
    let project = fs::read(&project_path)
        .with_context(|| format!("cannot read {}", project_path.display()))?;

    let mut sha256 = BTreeMap::from([("project".to_string(), sha256_bytes(&project))]);
    let mut tasks = Vec::new();
    for id in ids {
        validate_id(&id, "task id")?;
        let (task, hash) = load_task(&dir.join("tasks").join(&id), &id)
            .with_context(|| format!("in benchmark task {id}"))?;
        sha256.insert(format!("task {id}"), hash);
        tasks.push(task);
    }

    let mut prompts = BTreeMap::new();
    for name in [
        CODER_BRIEF,
        REVIEWER_BRIEF,
        FIXER_BRIEF,
        control::BRIEF,
        grill::PROMPT,
        OWNER_PROMPT,
        SPEC_PROMPT,
        list::BEFORE,
        list::AFTER,
    ] {
        let text = fs::read_to_string(rsdd_repo.join(name))
            .with_context(|| format!("cannot read {name}"))?;
        sha256.insert(name.to_string(), sha256_bytes(text.as_bytes()));
        limit::brief(name, &text, args.question_limit)?;
        prompts.insert(name.to_string(), text);
    }
    for (name, text) in TEXTS {
        sha256.insert(format!("text {name}"), sha256_bytes(text.as_bytes()));
    }

    sha256.insert(
        "limit sentences".to_string(),
        sha256_bytes(format!("{:?}", limit::SENTENCES).as_bytes()),
    );

    sha256.insert(
        "list line limit".to_string(),
        sha256_bytes(list::MAX_LINES.to_string().as_bytes()),
    );

    let (skills, skills_commit) = match &args.grill_skills {
        Some(path) => {
            let path = canonical_dir(path, "skills repository")?;
            (
                grill::skill_dirs(&path)?,
                Some(git(&path, &["rev-parse", "HEAD"])?),
            )
        }
        None if !args.report_only && variants.iter().any(|v| [SDD, SDD_CAPPED].contains(v)) => {
            bail!("the sdd and sdd-capped variants need --grill-skills")
        }
        None => (Vec::new(), None),
    };

    let settings = AgentSettings {
        bin: args.bin.clone(),
        ..AgentSettings::default()
    };
    let setup_path = layout.root.join(SETUP_FILE);
    let stored: Option<Setup> = if setup_path.exists() {
        Some(read_json(&setup_path)?)
    } else {
        None
    };
    let agent_version = match &stored {
        Some(stored) if args.report_only => stored.agent_version.clone(),
        _ => agent::adapter("claude", &settings)?.version()?,
    };
    let model = args
        .model
        .clone()
        .or_else(|| stored.as_ref().map(|s| s.model.clone()))
        .context("--model is required for a new output directory")?;
    let mut setup = Setup {
        schema: 1,
        created_at: now(),
        tool_version: TOOL_VERSION.to_string(),
        rsdd_commit: git(&rsdd_repo, &["rev-parse", "HEAD"])?,
        model,
        effort: args
            .effort
            .clone()
            .or_else(|| stored.as_ref().and_then(|s| s.effort.clone())),
        agent: "claude".to_string(),
        agent_version,
        max_turns: args.max_turns,
        test_timeout: args.test_timeout,
        question_limit: Some(args.question_limit),
        base,
        grill_skills: skills_commit,
        sha256,
    };
    let mut changed = Vec::new();
    match stored {
        // A report describes the runs as they were made.
        Some(stored) if args.report_only => {
            changed = changed_inputs(&setup, &stored);
            if setup.base != stored.base {
                changed.push("the benchmark commit changed".to_string());
            }
            setup = stored;
        }
        Some(stored) => {
            merge_setup(&mut setup, &stored)?;
            if stored != setup {
                write_json(&setup_path, &setup)?;
            }
        }
        None => write_json(&setup_path, &setup)?,
    }

    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    // With several benchmarks, also the other ones and their results.
    let mut deny = vec![layout.root.clone(), rsdd_repo];
    deny.extend(all_dirs.iter().cloned());
    if all_dirs.len() > 1 {
        deny.push(canonical_dir(&args.out, "output directory")?);
    }
    for name in [
        "rsdd-bench",
        "rsdd-inputs",
        "rsdd-reference",
        "rsdd-offline",
        ".claude/projects",
    ] {
        deny.push(home.join(name));
    }
    deny.push(layout.cache.join("worktrees"));
    deny.push(layout.staging_of("offline"));
    let mut forbidden = deny.clone();
    forbidden.push(layout.cache.clone());
    Ok(Bench {
        name,
        layout,
        repo,
        project,
        tasks,
        settings,
        setup,
        changed,
        prompts,
        skills,
        deny,
        forbidden,
        home,
    })
}

fn changed_inputs(setup: &Setup, stored: &Setup) -> Vec<String> {
    stored
        .sha256
        .iter()
        .filter(|(key, hash)| setup.sha256.get(*key).is_some_and(|now| now != *hash))
        .map(|(key, _)| format!("{key} changed"))
        .collect()
}

/// Tasks and the grill skills may be added later; what is recorded must stay
/// as it was.
fn merge_setup(setup: &mut Setup, stored: &Setup) -> Result<()> {
    let mut problems = changed_inputs(setup, stored);
    for (key, hash) in &stored.sha256 {
        setup
            .sha256
            .entry(key.clone())
            .or_insert_with(|| hash.clone());
    }
    if stored.grill_skills.is_some() {
        if setup.grill_skills.is_some() && setup.grill_skills != stored.grill_skills {
            problems.push("the grill-me skills changed".to_string());
        }
        setup.grill_skills = stored.grill_skills.clone();
    }
    let limit = |setup: &Setup| {
        setup
            .question_limit
            .map_or("not enforced".to_string(), |n| n.to_string())
    };
    for (what, old, new) in [
        ("question limit", &limit(stored), &limit(setup)),
        ("model", &stored.model, &setup.model),
        ("agent version", &stored.agent_version, &setup.agent_version),
        ("benchmark commit", &stored.base, &setup.base),
        (
            "effort",
            &format!("{:?}", stored.effort),
            &format!("{:?}", setup.effort),
        ),
        (
            "turn cap",
            &stored.max_turns.to_string(),
            &setup.max_turns.to_string(),
        ),
        (
            "test timeout",
            &stored.test_timeout.to_string(),
            &setup.test_timeout.to_string(),
        ),
    ] {
        if old != new {
            problems.push(format!("{what} was {old}, now {new}"));
        }
    }
    if !problems.is_empty() {
        bail!(
            "the output directory was started with another setup: {}; use a new output directory",
            problems.join("; ")
        );
    }
    setup.created_at = stored.created_at.clone();
    setup.tool_version = stored.tool_version.clone();
    setup.rsdd_commit = stored.rsdd_commit.clone();
    Ok(())
}

fn dirs_in(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    names.sort();
    if names.is_empty() {
        bail!("{} has no task directories", dir.display());
    }
    Ok(names)
}

/// Checks that the intent, expected.json and the hidden tests name the same
/// requirements.
fn load_task(dir: &Path, id: &str) -> Result<(Task, String)> {
    let read = |name: &str| {
        fs::read(dir.join(name))
            .with_context(|| format!("cannot read {}", dir.join(name).display()))
    };
    let mut hashes = String::new();
    for name in ["task.md", "intent.md", "expected.json"] {
        hashes.push_str(&sha256_bytes(&read(name)?));
    }
    let expected: BTreeMap<String, Requirement> =
        serde_json::from_slice(&read("expected.json")?).context("cannot parse expected.json")?;
    let mut requirements: BTreeMap<String, Requirement> = expected
        .into_iter()
        .map(|(key, value)| (key.to_uppercase(), value))
        .collect();
    let intent = String::from_utf8(read("intent.md")?).context("intent.md is not UTF-8")?;
    let mut titles = BTreeMap::new();
    for line in intent.lines() {
        let Some((key, title)) = line.strip_prefix("### ").and_then(|r| r.split_once('.')) else {
            continue;
        };
        if is_requirement(key) {
            titles.insert(key.to_string(), title.trim().to_string());
        }
    }
    if titles.is_empty() || !titles.keys().eq(requirements.keys()) {
        bail!(
            "intent.md has the requirements {:?}, expected.json has {:?}",
            titles.keys().collect::<Vec<_>>(),
            requirements.keys().collect::<Vec<_>>()
        );
    }
    let hidden_tests = dir.join("hidden_tests");
    let mut files = Vec::new();
    score::walk(&hidden_tests, &hidden_tests, &mut files)?;
    let mut test_names = BTreeSet::new();
    for file in files {
        if file.iter().any(|part| part == "__pycache__") {
            continue;
        }
        let bytes = fs::read(hidden_tests.join(&file))?;
        hashes.push_str(&format!("{}{}", file.display(), sha256_bytes(&bytes)));
        if file.extension().is_some_and(|e| e == "py") {
            for line in String::from_utf8_lossy(&bytes).lines() {
                let line = line.trim_start();
                let line = line.strip_prefix("async ").unwrap_or(line);
                if let Some((name, _)) = line
                    .strip_prefix("def ")
                    .and_then(|rest| rest.split_once('('))
                    && name.starts_with("test")
                {
                    test_names.insert(name.trim().to_string());
                }
            }
        }
    }
    for (key, requirement) in &mut requirements {
        if !(1..=3).contains(&requirement.weight) {
            bail!("the weight of {key} must be 1, 2 or 3");
        }
        requirement.title = titles[key].clone();
        let prefix = format!("test_{}_", key.to_lowercase());
        if !test_names.iter().any(|name| name.starts_with(&prefix)) {
            bail!("no hidden test is named `{prefix}...`");
        }
    }
    if !test_names
        .iter()
        .any(|name| name.starts_with("test_basic_"))
    {
        bail!("no hidden test is named `test_basic_...`");
    }
    Ok((
        Task {
            id: id.to_string(),
            dir: dir.to_path_buf(),
            requirements,
            hidden_tests,
            test_names,
        },
        sha256_bytes(hashes.as_bytes()),
    ))
}

fn is_requirement(key: &str) -> bool {
    key.strip_prefix('R')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// A copy with everything, `.git` included.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if to.exists() {
        fs::remove_dir_all(to)?;
    }
    let status = Command::new("cp").arg("-a").arg(from).arg(to).status()?;
    if !status.success() {
        bail!("cannot copy {} to {}", from.display(), to.display());
    }
    Ok(())
}

/// A clone that does not name where it came from.
fn clone(repo: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().context("clone path has no parent")?;
    fs::create_dir_all(parent)?;
    git(
        parent,
        &[
            "clone",
            "--quiet",
            "--no-hardlinks",
            "--single-branch",
            "--no-tags",
            &path_text(repo),
            &path_text(target),
        ],
    )?;
    git(target, &["remote", "remove", "origin"])?;
    let logs = target.join(".git/logs");
    if logs.exists() {
        fs::remove_dir_all(logs)?;
    }
    Ok(())
}

fn run_dir(root: &Path, task: &str, variant: &str, run: u32) -> PathBuf {
    root.join("runs")
        .join(task)
        .join(variant)
        .join(format!("{run:02}"))
}

fn baseline_path(bench: &Bench, task: &Task) -> PathBuf {
    bench
        .layout
        .root
        .join("baseline")
        .join(format!("{}.json", task.id))
}

/// Scores the untouched repository, to show what holds before any work.
fn score_baselines(bench: &Bench) -> Result<()> {
    for task in &bench.tasks {
        let path = baseline_path(bench, task);
        if !path.exists() {
            fs::create_dir_all(path.parent().expect("parent"))?;
            let score = score_repo(bench, task, &bench.repo, "baseline")?;
            write_json(&path, &score)?;
        }
    }
    Ok(())
}

fn score_repo(bench: &Bench, task: &Task, repo: &Path, key: &str) -> Result<Score> {
    let work = fresh_staging(&staging_dir(bench, task, &format!("score {key}")))?;
    let result = score::score(
        repo,
        &bench.repo,
        task,
        &work,
        Duration::from_secs(bench.setup.test_timeout),
    );
    fs::remove_dir_all(&work)?;
    result
}

/// Opaque, and different for every output directory.
fn staging_dir(bench: &Bench, task: &Task, key: &str) -> PathBuf {
    let key = format!("{}\n{}\n{key}", bench.layout.root.display(), task.id);
    bench
        .layout
        .staging_of("work")
        .join(&sha256_bytes(key.as_bytes())[..16])
}

fn process(bench: &Bench, task: &Task, variant: &str, run: u32) -> Result<(String, bool)> {
    let dir = run_dir(&bench.layout.root, &task.id, variant, run);
    let mut notes = Vec::new();
    let record = keep_or_run(
        &dir,
        RUN_FILE,
        "run",
        &mut notes,
        |r: &RunRecord| r.state == "done",
        || run_variant(bench, task, variant, run, &dir),
    )?;
    if record.state != "done" {
        notes.push(format!(
            "failed: {}",
            record.error.as_deref().unwrap_or("unknown error")
        ));
        return Ok((notes.join("; "), false));
    }
    let score_path = dir.join(SCORE_FILE);
    let score: Score = if score_path.exists() {
        read_json(&score_path)?
    } else {
        let key = format!("{variant} {run}");
        let score = score_repo(bench, task, &dir.join(FINAL_DIR), &key)?;
        write_json(&score_path, &score)?;
        score
    };
    notes.push(format!(
        "done: {} of {} requirements pass, {} questions{}",
        score.requirements.values().filter(|ok| **ok).count(),
        score.requirements.len(),
        record.questions.len(),
        if record.audit.is_empty() {
            ""
        } else {
            ", FLAGGED by the audit"
        }
    ));
    Ok((notes.join("; "), true))
}

fn run_variant(
    bench: &Bench,
    task: &Task,
    variant: &str,
    run: u32,
    dir: &Path,
) -> Result<RunRecord> {
    fs::create_dir_all(dir)?;
    let key = format!("{variant} {run}");
    let staging = fresh_staging(&staging_dir(bench, task, &key))?;
    let owner_dir = fresh_staging(&staging_dir(bench, task, &format!("{key} owner")))?;
    let mut unit = Unit {
        bench,
        task,
        dir,
        repo: staging.join("repo"),
        staging,
        owner_dir,
        costs: HashMap::new(),
        rounds: 0,
        record: RunRecord {
            schema: 1,
            task: task.id.clone(),
            variant: variant.to_string(),
            run,
            state: "failed".to_string(),
            error: None,
            notes: Vec::new(),
            questions: Vec::new(),
            unanswered: Vec::new(),
            coder_changed_nothing: false,
            interview_turns: 0,
            turn_cap_hit: false,
            sessions: Vec::new(),
            audit: Vec::new(),
            diff_sha256: None,
            started_at: now(),
            ended_at: String::new(),
        },
    };
    let result = match variant {
        DIRECT => unit.direct(),
        RSDD | RSDD_LIST => unit.rsdd(run, variant == RSDD_LIST),
        CONTROL_LIST => unit.control_list(),
        SDD_REVIEW => unit.sdd_review(run),
        CONTROL_REVIEW => unit.control_review(run),
        CONTROL => unit.control(),
        HYBRID => unit.hybrid(),
        SDD_CAPPED => unit.sdd(Some(bench.question_limit()?)),
        SDD => unit.sdd(None),
        other => bail!("unknown variant `{other}`"),
    }
    .and_then(|()| unit.finish());
    match result {
        Ok(()) => unit.record.state = "done".to_string(),
        Err(error) => unit.record.error = Some(format!("{error:#}")),
    }
    unit.record.ended_at = now();
    // The homes link the user's credentials and the owner's files hold the
    // intent, so neither stays behind.
    fs::remove_dir_all(&unit.owner_dir)?;
    fs::remove_dir_all(&unit.staging)?;
    write_json(&dir.join(RUN_FILE), &unit.record)?;
    Ok(unit.record)
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    Code,
    Interview,
}

impl Access {
    /// Nobody can answer a permission prompt, so what a session needs is
    /// allowed up front and everything else is refused.
    fn args(self) -> Vec<String> {
        let mut args = vec!["--permission-prompts", "none", "--permission-mode"];
        match self {
            Access::Read => args.push("manual"),
            Access::Code => args.extend([
                "acceptEdits",
                "--allowedTools",
                "Bash(python3 *),Bash(python *)",
            ]),
            Access::Interview => args.extend([
                "manual",
                "--allowedTools",
                "Skill(grill-me),Skill(grilling)",
            ]),
        }
        args.into_iter().map(str::to_string).collect()
    }
}

struct Unit<'a> {
    bench: &'a Bench,
    task: &'a Task,
    dir: &'a Path,
    staging: PathBuf,
    repo: PathBuf,
    owner_dir: PathBuf,
    /// Session id to the total its last call reported.
    costs: HashMap<String, f64>,
    rounds: usize,
    record: RunRecord,
}

impl Bench {
    fn question_limit(&self) -> Result<usize> {
        self.setup
            .question_limit
            .context("the setup has no question limit")
    }
}

/// One item of a message to the human, with the answer to it.
struct Item {
    question: Question,
    answer: Answer,
    is_list: bool,
}

/// A session that can be resumed.
struct Open {
    role: &'static str,
    access: Access,
    cwd: PathBuf,
    staging: PathBuf,
    id: String,
    env: AgentEnv,
    text: String,
}

impl Unit<'_> {
    fn note(&mut self, text: String) {
        self.record.notes.push(text);
    }

    fn role_dir(&self, role: &str) -> Result<PathBuf> {
        fresh_staging(&self.staging.join(role))
    }

    fn start(
        &mut self,
        role: &'static str,
        access: Access,
        cwd: &Path,
        staging: &Path,
        prompt: &str,
    ) -> Result<Open> {
        let run = self.call(role, access, cwd, staging, prompt, Mode::Headless)?;
        Ok(Open {
            role,
            access,
            cwd: cwd.to_path_buf(),
            staging: staging.to_path_buf(),
            id: run.record.id,
            env: run.env,
            text: run.final_text,
        })
    }

    fn resume(&mut self, open: &mut Open, prompt: &str) -> Result<()> {
        let run = self.call(
            open.role,
            open.access,
            &open.cwd,
            &open.staging,
            prompt,
            Mode::Resume {
                session_id: &open.id,
                env: &open.env,
            },
        )?;
        open.id = run.record.id;
        open.text = run.final_text;
        Ok(())
    }

    fn call(
        &mut self,
        role: &'static str,
        access: Access,
        cwd: &Path,
        staging: &Path,
        prompt: &str,
        mode: Mode,
    ) -> Result<SessionRun> {
        let bench = self.bench;
        let adapter: Box<dyn AgentCli> = agent::adapter(
            "claude",
            &AgentSettings {
                args: access.args(),
                ..bench.settings.clone()
            },
        )?;
        let name = format!("{:02}.{role}", self.record.sessions.len() + 1);
        let is_owner = staging.starts_with(&self.owner_dir);
        let mut deny = bench.deny.clone();
        if !is_owner {
            deny.push(self.owner_dir.clone());
        }
        let run = execute_session(
            adapter.as_ref(),
            &bench.setup.model,
            bench.setup.effort.as_deref(),
            &bench.layout.root,
            self.dir,
            SessionPlan {
                role,
                file_suffix: Some(&name),
                prompt,
                cwd,
                staging,
                skills: if access == Access::Interview {
                    &bench.skills
                } else {
                    &[]
                },
                deny: &deny,
                mode,
            },
        )?;

        let result: Value = match &run.record.stdout {
            Some(file) => {
                serde_json::from_slice(&fs::read(self.dir.join(&file.file))?).unwrap_or_default()
            }
            None => Value::Null,
        };
        // A resumed session reports its whole cost so far.
        let cost_usd = result["total_cost_usd"].as_f64().map(|total| {
            let before = self.costs.insert(run.record.id.clone(), total);
            before.filter(|b| *b <= total).map_or(total, |b| total - b)
        });
        self.record.sessions.push(SessionRow {
            name: name.clone(),
            role: role.to_string(),
            id: run.record.id.clone(),
            seconds: seconds(&run.record.started_at, &run.record.ended_at),
            cost_usd,
            refused_calls: result["permission_denials"].as_array().map_or(0, Vec::len),
            is_error: run.record.is_error,
        });
        self.audit(&name, cwd, staging, is_owner)?;
        if run.record.is_error {
            let said: String = run.final_text.chars().take(300).collect();
            bail!("the {role} session ({name}) reported an error: {said}");
        }
        Ok(run)
    }

    /// Reads every transcript in the session's home, subagents included. A
    /// missing transcript is flagged, because nothing was checked.
    fn audit(&mut self, name: &str, cwd: &Path, staging: &Path, is_owner: bool) -> Result<()> {
        let own = [if is_owner {
            &self.owner_dir
        } else {
            &self.staging
        }
        .clone()];
        let scope = audit::Scope {
            cwd,
            home: &self.bench.home,
            own: &own,
            forbidden: &self.bench.forbidden,
        };
        let home = staging.join("home");
        let mut files = Vec::new();
        score::walk(&home, &home, &mut files)?;
        files.retain(|f| f.extension().is_some_and(|e| e == "jsonl"));
        if files.is_empty() {
            self.record.notes.push(format!(
                "session {name} left no transcript, so it was not audited"
            ));
        }
        for file in files {
            for finding in audit::scan(&fs::read(home.join(file))?, &scope) {
                // A resumed session's transcript repeats its earlier calls.
                if !self.record.audit.iter().any(|f| f.finding == finding) {
                    self.record.audit.push(Flag {
                        session: name.to_string(),
                        finding,
                    });
                }
            }
        }
        Ok(())
    }

    fn task_text(&self) -> Result<String> {
        fs::read_to_string(self.task.dir.join("task.md")).context("cannot read task.md")
    }

    fn prompt(&self, name: &str, values: &[(&str, &str)]) -> Result<String> {
        render(brief_or_all(name, &self.bench.prompts[name]), values)
    }

    /// A brief with its limit set to `limit` questions.
    fn limited_prompt(&self, name: &str, limit: usize, values: &[(&str, &str)]) -> Result<String> {
        let text = limit::brief(name, &self.bench.prompts[name], limit)?;
        render(brief_or_all(name, &text), values)
    }

    /// Questions the human still answers.
    fn questions_left(&self) -> Result<usize> {
        let limit = self.bench.question_limit()?;
        Ok(limit.saturating_sub(self.record.questions.len()))
    }

    fn leave_unanswered(&mut self, asked: Vec<String>) {
        let session = self
            .record
            .sessions
            .iter()
            .rfind(|s| s.role != "owner")
            .map_or(String::new(), |s| s.name.clone());
        self.note(format!(
            "{} of the questions of session {session} went beyond the limit and did not reach the human",
            asked.len()
        ));
        self.record
            .unanswered
            .extend(asked.into_iter().map(|asked| Unanswered {
                session: session.clone(),
                asked,
            }));
    }

    /// The coder with its unchanged brief; `task` is all it gets.
    fn code(&mut self, task: &str) -> Result<()> {
        let staging = self.role_dir("coder")?;
        let task_file = staging.join("task.md");
        fs::write(&task_file, task)?;
        fs::write(self.dir.join("coder-task.md"), task)?;
        let prompt = self.prompt(
            CODER_BRIEF,
            &[
                ("TASK_FILE", &path_text(&task_file)),
                ("REPO_DIR", &path_text(&self.repo)),
                ("PROTECTED_FILES", NO_PROTECTED_FILES),
            ],
        )?;
        let repo = self.repo.clone();
        let coder = self.start(
            "coder",
            Access::Code,
            &repo,
            &staging,
            &(prompt + TOOLS_NOTE),
        )?;
        let reply = coder.text.trim();
        if reply != "done" {
            let reply: String = reply.chars().take(300).collect();
            self.note(format!("the coder replied `{reply}` instead of `done`"));
        }
        let diff = self.diff()?;
        self.record.coder_changed_nothing = diff.is_empty();
        let comments = added_comments(&String::from_utf8_lossy(&diff));
        if !comments.is_empty() {
            self.note(format!(
                "the coder wrote {} comments although its brief forbids them",
                comments.len()
            ));
        }
        Ok(())
    }

    fn diff(&self) -> Result<Vec<u8>> {
        worktree::capture_diff(&self.repo, &self.bench.setup.base)
    }

    fn expect_unchanged(&mut self, who: &str, before: &[u8]) -> Result<()> {
        if self.diff()? != before {
            self.note(format!("the {who} session changed the repository"));
        }
        Ok(())
    }

    fn direct(&mut self) -> Result<()> {
        clone(&self.bench.repo, &self.repo)?;
        self.code(&self.task_text()?)
    }

    fn control(&mut self) -> Result<()> {
        clone(&self.bench.repo, &self.repo)?;
        let task = self.ask_before_code(self.bench.question_limit()?)?;
        self.code(&task)
    }

    /// The control brief before the code, then the review after it, within one
    /// limit.
    fn hybrid(&mut self) -> Result<()> {
        clone(&self.bench.repo, &self.repo)?;
        let task = self.ask_before_code(limit::HYBRID_BEFORE)?;
        self.code(&task)?;
        // The reviewer must not find the coder's session.
        for role in ["asker", "coder"] {
            fs::remove_dir_all(self.staging.join(role))?;
        }
        let diff = self.diff()?;
        self.review_and_fix(&task, &diff, !self.record.questions.is_empty(), false)
    }

    /// The task with the answers to at most `limit` questions.
    fn ask_before_code(&mut self, limit: usize) -> Result<String> {
        let task = self.task_text()?;
        let staging = self.role_dir("asker")?;
        let task_file = staging.join("task.md");
        fs::write(&task_file, &task)?;
        let prompt = self.limited_prompt(
            control::BRIEF,
            limit,
            &[
                ("TASK_FILE", &path_text(&task_file)),
                ("REPO_DIR", &path_text(&self.repo)),
            ],
        )?;
        let repo = self.repo.clone();
        let asker = self.start("control", Access::Read, &repo, &staging, &prompt)?;
        self.expect_unchanged("control", &[])?;
        let section = decision_section(&asker.text);
        if section.blocks.is_empty() && !section.says_no_decisions() {
            self.note("the control output has no readable questions".to_string());
        }
        if section.blocks.len() > limit {
            self.note(format!(
                "the control output has {} questions; at most {limit} are allowed",
                section.blocks.len()
            ));
        }
        let questions = questions_of(&section.blocks);
        if questions.is_empty() {
            return Ok(task);
        }
        let answers = self.ask(&questions, limit)?;
        let mut text = format!("{}\n\n---\n\n{CONTROL_HEADER}", task.trim_end());
        for (i, (question, answer)) in questions.iter().zip(&answers).enumerate() {
            text.push_str(&task_answer(i + 1, question, answer));
        }
        Ok(text)
    }

    /// Continues from the finished `variant` run of the same task and number:
    /// its directory, its record and its diff.
    fn start_from(&mut self, variant: &str, run: u32) -> Result<(PathBuf, RunRecord, Vec<u8>)> {
        let dir = run_dir(&self.bench.layout.root, &self.task.id, variant, run);
        let record: RunRecord = read_json(&dir.join(RUN_FILE))
            .with_context(|| format!("there is no {variant} run to start from"))?;
        if record.state != "done" {
            bail!("the {variant} run is not finished");
        }
        copy_tree(&dir.join(FINAL_DIR), &self.repo)?;
        let diff = self.diff()?;
        if record.diff_sha256.as_ref() != Some(&sha256_bytes(&diff)) {
            bail!("the repository of the {variant} run changed");
        }
        Ok((dir, record, diff))
    }

    fn rsdd(&mut self, run: u32, list: bool) -> Result<()> {
        let (_, _, diff) = self.start_from(DIRECT, run)?;
        self.review_and_fix(&self.task_text()?, &diff, false, list)
    }

    /// The review of `rsdd-list` on the result of the capped interview. The
    /// limit counts from here; the reviewer sees the interview, not the spec.
    fn sdd_review(&mut self, run: u32) -> Result<()> {
        let (dir, record, diff) = self.start_from(SDD_CAPPED, run)?;
        let mut task = self.task_text()?;
        let settled = !record.questions.is_empty();
        if settled {
            task = format!(
                "{}\n\n---\n\n{CONTROL_HEADER}{}",
                task.trim_end(),
                interview_text(&dir, &record)?
            );
        }
        self.review_and_fix(&task, &diff, settled, true)
    }

    /// The review of `rsdd-list` on the result of `control-list`. The limit
    /// counts from here; the reviewer sees the task as the coder got it, with
    /// the first message and its answers.
    fn control_review(&mut self, run: u32) -> Result<()> {
        let (dir, record, diff) = self.start_from(CONTROL_LIST, run)?;
        let task = fs::read_to_string(dir.join("coder-task.md"))
            .context("cannot read the coder's task")?;
        self.review_and_fix(&task, &diff, !record.questions.is_empty(), true)
    }

    /// `control` with a list of decisions as the last item of its message.
    fn control_list(&mut self) -> Result<()> {
        clone(&self.bench.repo, &self.repo)?;
        let limit = self.bench.question_limit()?;
        let task = self.task_text()?;
        let staging = self.role_dir("asker")?;
        let task_file = staging.join("task.md");
        fs::write(&task_file, &task)?;
        let prompt = self.prompt(
            list::BEFORE,
            &[
                ("TASK_FILE", &path_text(&task_file)),
                ("REPO_DIR", &path_text(&self.repo)),
                ("QUESTION_LIMIT", &(limit - 1).to_string()),
                ("LINE_LIMIT", &list::MAX_LINES.to_string()),
            ],
        )?;
        let repo = self.repo.clone();
        let mut asker = self.start("control", Access::Read, &repo, &staging, &prompt)?;
        self.check_list_message(&mut asker, Timing::Before, limit - 1)?;
        self.expect_unchanged("control", &[])?;
        let items = self.ask_message(&asker.text, Timing::Before, limit)?;
        if items.is_empty() {
            return self.code(&task);
        }
        let mut text = format!("{}\n\n---\n\n{CONTROL_HEADER}", task.trim_end());
        for (i, item) in items.iter().enumerate() {
            if item.is_list {
                text.push_str(&list::task_text(i + 1, &item.question, &item.answer));
            } else {
                text.push_str(&task_answer(i + 1, &item.question, &item.answer));
            }
        }
        self.code(&text)
    }

    /// Sends a message with a list back once if it breaks the format.
    fn check_list_message(
        &mut self,
        session: &mut Open,
        timing: Timing,
        questions: usize,
    ) -> Result<()> {
        let role = session.role;
        let found = list::violations(&session.text, timing, questions);
        if found.is_empty() {
            return Ok(());
        }
        self.note(format!(
            "the {role} output was sent back once: {}",
            found.join("; ")
        ));
        let problems: String = found.iter().map(|v| format!("- {v}\n")).collect();
        self.resume(
            session,
            &render(list::SEND_BACK, &[("PROBLEMS", &problems)])?,
        )?;
        let again = list::violations(&session.text, timing, questions);
        if !again.is_empty() {
            self.note(format!(
                "the {role} output still breaks the rules: {}",
                again.join("; ")
            ));
        }
        Ok(())
    }

    /// Puts the questions and the list to the human as one message of at most
    /// `limit` items. The list keeps its place even if there are too many
    /// questions; what goes beyond a limit does not reach the human.
    fn ask_message(&mut self, text: &str, timing: Timing, limit: usize) -> Result<Vec<Item>> {
        let mut questions = questions_of(&decision_section(text).blocks);
        let mut lines = list::lines(text);
        if lines.len() > list::MAX_LINES {
            self.note(format!(
                "{} lines of the list went beyond the limit and did not reach the human",
                lines.len() - list::MAX_LINES
            ));
            lines.truncate(list::MAX_LINES);
        }
        let beyond = questions.split_off(questions.len().min(limit - 1));
        if !beyond.is_empty() {
            self.leave_unanswered(beyond.iter().map(|q| q.title.clone()).collect());
        }
        if !lines.is_empty() {
            questions.push(list::item(&lines, timing));
        }
        if questions.is_empty() {
            return Ok(Vec::new());
        }
        let answers = self.ask(&questions, limit)?;
        if !lines.is_empty() {
            let asked = self.record.questions.last_mut().expect("the list");
            asked.list_lines = Some(lines.len());
        }
        let last = questions.len() - 1;
        let mut items: Vec<Item> = questions
            .into_iter()
            .zip(answers)
            .enumerate()
            .map(|(i, (question, answer))| Item {
                question,
                answer,
                is_list: !lines.is_empty() && i == last,
            })
            .collect();
        for question in beyond {
            items.push(Item {
                answer: limit::no_answer(items.len() + 1, &question.title),
                question,
                is_list: false,
            });
        }
        Ok(items)
    }

    /// The reviewer, the human and the fixer, on a repository with the coder's
    /// `diff`. `task` holds the answers given before the code, if any
    /// (`settled`). With `list`, the message ends with a list of decisions.
    fn review_and_fix(&mut self, task: &str, diff: &[u8], settled: bool, list: bool) -> Result<()> {
        let limit = self.questions_left()?;
        let staging = self.role_dir("reviewer")?;
        let task_file = staging.join("task.md");
        let diff_file = staging.join("diff.patch");
        fs::write(&task_file, task)?;
        fs::write(&diff_file, diff)?;
        let (task_path, diff_path) = (path_text(&task_file), path_text(&diff_file));
        let repo_path = path_text(&self.repo);
        let paths = [
            ("TASK_FILE", task_path.as_str()),
            ("DIFF_FILE", diff_path.as_str()),
            ("REPO_DIR", repo_path.as_str()),
        ];
        let mut prompt = if list {
            let questions = (limit - 1).to_string();
            let lines = list::MAX_LINES.to_string();
            let mut values = paths.to_vec();
            values.extend([
                ("QUESTION_LIMIT", questions.as_str()),
                ("LINE_LIMIT", lines.as_str()),
            ]);
            self.prompt(list::AFTER, &values)?
        } else {
            self.limited_prompt(REVIEWER_BRIEF, limit, &paths)?
        };
        if settled {
            prompt.push_str(limit::REVIEWER_NOTE);
        }
        let repo = self.repo.clone();
        let mut reviewer = self.start("reviewer", Access::Read, &repo, &staging, &prompt)?;
        let found = if list {
            self.check_list_message(&mut reviewer, Timing::After, limit - 1)?;
            Vec::new()
        } else {
            review_violations_within(&reviewer.text, limit)
        };
        if !found.is_empty() {
            self.note(format!(
                "the review was sent back once: {}",
                found.join("; ")
            ));
            self.resume(&mut reviewer, &resume_prompt(&found))?;
            let again = review_violations_within(&reviewer.text, limit);
            if !again.is_empty() {
                self.note(format!(
                    "the review still breaks the rules: {}",
                    again.join("; ")
                ));
            }
        }
        self.expect_unchanged("reviewer", diff)?;
        fs::write(self.dir.join("review.md"), &reviewer.text)?;

        let items = if list {
            self.ask_message(&reviewer.text, Timing::After, limit)?
        } else {
            let questions = questions_of(&decision_section(&reviewer.text).blocks);
            let answers = if questions.is_empty() {
                Vec::new()
            } else {
                self.ask(&questions, limit)?
            };
            let item = |(question, answer)| Item {
                question,
                answer,
                is_list: false,
            };
            questions.into_iter().zip(answers).map(item).collect()
        };
        let mut spec = format!("# Spec\n## Task\n{}\n## Decisions\n", task.trim_end());
        if items.is_empty() {
            spec.push_str("None.\n");
        }
        for (i, item) in items.iter().enumerate() {
            spec.push_str(&if item.is_list {
                list::spec_text(i + 1, &item.question, &item.answer)
            } else {
                spec_line(i + 1, &item.question, &item.answer)
            });
        }

        let staging = self.role_dir("fixer")?;
        let spec_file = staging.join("spec.md");
        let diff_file = staging.join("diff.patch");
        fs::write(&spec_file, &spec)?;
        fs::write(&diff_file, diff)?;
        let prompt = self.prompt(
            FIXER_BRIEF,
            &[
                ("SPEC_FILE", &path_text(&spec_file)),
                ("DIFF_FILE", &path_text(&diff_file)),
                ("REPO_DIR", &path_text(&self.repo)),
                ("PROTECTED_FILES", NO_PROTECTED_FILES),
            ],
        )?;
        let mut fixer = self.start(
            "fixer",
            Access::Code,
            &repo,
            &staging,
            &(prompt + TOOLS_NOTE),
        )?;
        for round in 0.. {
            let Some(question) = fixer_question(&fixer.text) else {
                break;
            };
            if round == FIXER_ROUNDS {
                self.note(format!(
                    "the fixer still had a question after {FIXER_ROUNDS} rounds and stopped"
                ));
                break;
            }
            let answers = self.ask(std::slice::from_ref(&question), usize::MAX)?;
            spec.push_str(&spec_line(items.len() + round + 1, &question, &answers[0]));
            fs::write(&spec_file, &spec)?;
            let prompt = render(FIXER_CONTINUE, &[("SPEC_FILE", &path_text(&spec_file))])?;
            self.resume(&mut fixer, &prompt)?;
        }
        fs::write(self.dir.join("spec.md"), &spec)?;
        fs::write(self.dir.join("fixer.md"), &fixer.text)?;
        Ok(())
    }

    /// With a limit, the interview ends when that many questions are answered.
    fn sdd(&mut self, limit: Option<usize>) -> Result<()> {
        clone(&self.bench.repo, &self.repo)?;
        let task = self.task_text()?;
        let staging = self.role_dir("interviewer")?;
        let task_file = staging.join("task.md");
        fs::write(&task_file, &task)?;
        let mut prompt = self.prompt(
            grill::PROMPT,
            &[
                ("TASK_FILE", &path_text(&task_file)),
                ("REPO_DIR", &path_text(&self.repo)),
            ],
        )?;
        let limit_text = limit.map(|n| n.to_string()).unwrap_or_default();
        if limit.is_some() {
            prompt.push_str(&render(limit::INTERVIEW, &[("LIMIT", &limit_text)])?);
        }
        let spec_prompt = self.prompt(SPEC_PROMPT, &[])?;
        let repo = self.repo.clone();
        let mut grill = self.start("grill", Access::Interview, &repo, &staging, &prompt)?;
        let mut owner = None;
        loop {
            if grill.text.trim().is_empty() {
                bail!("the interviewer's message is empty");
            }
            let left = match limit {
                Some(_) => self.questions_left()?,
                None => usize::MAX,
            };
            let answers = self.ask_owner(&mut owner, &grill.text, None, left)?;
            if answers.is_empty() {
                self.resume(&mut grill, &spec_prompt)?;
                break;
            }
            self.record.interview_turns += 1;
            if answers.len() == left {
                let used_up = render(limit::USED_UP, &[("LIMIT", &limit_text)])?;
                let prompt = format!("{}\n\n{used_up}{spec_prompt}", owner::reply(&answers));
                self.resume(&mut grill, &prompt)?;
                break;
            }
            self.resume(&mut grill, &owner::reply(&answers))?;
            if self.record.interview_turns == self.bench.setup.max_turns {
                self.record.turn_cap_hit = true;
                self.note(format!(
                    "the interview was cut off after {} owner replies",
                    self.record.interview_turns
                ));
                self.resume(&mut grill, &spec_prompt)?;
                break;
            }
        }
        if self.record.interview_turns == 0 {
            self.note("the interviewer asked nothing".to_string());
        }
        let spec = grill.text.trim();
        if spec.is_empty() {
            bail!("the interviewer wrote no specification");
        }
        self.expect_unchanged("grill", &[])?;
        fs::write(self.dir.join("spec.md"), spec)?;
        self.code(&format!(
            "{}\n\n---\n\n{SDD_HEADER}{spec}\n",
            task.trim_end()
        ))
    }

    /// One round of numbered questions, answered by a fresh owner session. The
    /// owner gets at most `most` of them and no more than the limit leaves; the
    /// rest is left to the implementer.
    fn ask(&mut self, questions: &[Question], most: usize) -> Result<Vec<Answer>> {
        let count = questions.len().min(most).min(self.questions_left()?);
        let (put, beyond) = questions.split_at(count);
        if !beyond.is_empty() {
            self.leave_unanswered(beyond.iter().map(|q| q.title.clone()).collect());
        }
        let mut answers = if put.is_empty() {
            Vec::new()
        } else {
            let text = owner::render_questions(put);
            self.ask_owner(&mut None, &text, Some(put), count)?
        };
        for question in beyond {
            answers.push(limit::no_answer(answers.len() + 1, &question.title));
        }
        Ok(answers)
    }

    /// Only the first `most` answers count and are returned.
    fn ask_owner(
        &mut self,
        owner: &mut Option<Open>,
        text: &str,
        questions: Option<&[Question]>,
        most: usize,
    ) -> Result<Vec<Answer>> {
        self.rounds += 1;
        let round = self.rounds;
        let known: BTreeSet<String> = self.task.requirements.keys().cloned().collect();
        if let Some(open) = owner {
            let file = open.staging.join(format!("questions-{round:02}.md"));
            fs::write(&file, text)?;
            let prompt = render(OWNER_NEXT, &[("QUESTIONS_FILE", &path_text(&file))])?;
            self.resume(open, &prompt)?;
        } else {
            let staging = fresh_staging(&self.owner_dir.join(format!("{round:02}")))?;
            let path = |name: &str| staging.join(name);
            let questions_file = path(&format!("questions-{round:02}.md"));
            fs::write(path("project.md"), &self.bench.project)?;
            fs::write(path("task.md"), self.task_text()?)?;
            fs::copy(self.task.dir.join("intent.md"), path("intent.md"))?;
            fs::write(&questions_file, text)?;
            let prompt = self.prompt(
                OWNER_PROMPT,
                &[
                    ("PROJECT_FILE", &path_text(&path("project.md"))),
                    ("TASK_FILE", &path_text(&path("task.md"))),
                    ("INTENT_FILE", &path_text(&path("intent.md"))),
                    ("QUESTIONS_FILE", &path_text(&questions_file)),
                ],
            )?;
            *owner = Some(self.start("owner", Access::Read, &staging, &staging, &prompt)?);
        }
        let open = owner.as_mut().expect("owner session");
        let mut answers = match owner::parse(&open.text, questions, &known) {
            Ok(answers) => answers,
            Err(problems) => {
                self.note(format!(
                    "the owner's output of round {round} was sent back once: {}",
                    problems.join("; ")
                ));
                self.resume(open, &owner::send_back(&problems))?;
                owner::parse(&open.text, questions, &known).map_err(|problems| {
                    anyhow::anyhow!(
                        "the owner's output of round {round} is invalid: {}",
                        problems.join("; ")
                    )
                })?
            }
        };
        if answers.len() > most {
            let beyond = answers.split_off(most);
            self.leave_unanswered(beyond.into_iter().map(|a| a.asked).collect());
        }
        for (i, answer) in answers.iter().enumerate() {
            self.record.questions.push(Asked {
                round,
                text: questions.map(|q| format!("{}\n{}", q[i].title, q[i].body)),
                answer: answer.clone(),
                list_lines: None,
            });
        }
        Ok(answers)
    }

    /// Keeps the final repository and its diff.
    fn finish(&mut self) -> Result<()> {
        let head = worktree::head(&self.repo)?;
        if head != self.bench.setup.base {
            self.note(format!("a session moved HEAD to {head}"));
        }
        let diff = self.diff()?;
        if diff.is_empty() {
            self.note("the final repository has no changes".to_string());
        }
        fs::write(self.dir.join(FINAL_DIFF), &diff)?;
        self.record.diff_sha256 = Some(sha256_bytes(&diff));
        copy_tree(&self.repo, &self.dir.join(FINAL_DIR))
    }
}

/// The skill's briefs are prompts as a whole; the engine's prompt files start
/// with a header for humans.
fn brief_or_all<'a>(name: &str, text: &'a str) -> &'a str {
    if name.starts_with("eval/") {
        brief_body(text)
    } else {
        text
    }
}

fn questions_of(blocks: &[Block]) -> Vec<Question> {
    blocks
        .iter()
        .map(|b| {
            let body = b.text.split_once('\n').map_or("", |(_, body)| body);
            Question::new(&b.title, body)
        })
        .collect()
}

/// A question and its answer in the coder's task.
fn task_answer(number: usize, question: &Question, answer: &Answer) -> String {
    format!(
        "## {number}. {}\n\n{}\n\n**Answer:** {}\n\n",
        question.title,
        question.body,
        owner::answer_text(question, answer)
    )
}

/// The messages of a finished interview with the human's answers. The message
/// of round n is the output of the nth interviewer session.
fn interview_text(dir: &Path, record: &RunRecord) -> Result<String> {
    let messages: Vec<&SessionRow> = record
        .sessions
        .iter()
        .filter(|s| s.role == "grill")
        .collect();
    let mut text = String::new();
    for round in 1..=record.interview_turns {
        let session = messages
            .get(round - 1)
            .with_context(|| format!("the record has no interviewer session for round {round}"))?;
        let path = dir.join(format!("output.{}.md", session.name));
        let message =
            fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        text.push_str(&format!("## Message {round}\n\n{}\n\n", message.trim()));
        for asked in record.questions.iter().filter(|q| q.round == round) {
            text.push_str(&format!(
                "**Answer** ({}): {}\n\n",
                asked.answer.asked.trim(),
                asked.answer.answer.trim()
            ));
        }
    }
    Ok(text)
}

/// A decision in the form of SKILL.md, step 5.
fn spec_line(number: usize, question: &Question, answer: &Answer) -> String {
    format!(
        "{number}. {}: {}\n   [{}]\n",
        question.title,
        owner::answer_text(question, answer).replace('\n', "\n   "),
        owner::mark(answer)
    )
}

fn fixer_question(text: &str) -> Option<Question> {
    let (_, rest) = text.split_once("## Question\n")?;
    let body = rest
        .split("\n## ")
        .next()
        .unwrap_or(rest)
        .trim_matches(['`', '\n']);
    let title = body
        .lines()
        .find_map(|line| line.trim().strip_prefix("- **Question:**"))
        .map_or("Question from the fixer", str::trim);
    Some(Question::new(title, body))
}

fn seconds(from: &str, to: &str) -> f64 {
    let parse = |text: &str| OffsetDateTime::parse(text, &Rfc3339).ok();
    match (parse(from), parse(to)) {
        (Some(from), Some(to)) => (to - from).as_seconds_f64(),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixer_question_is_told_from_a_report() {
        assert!(fixer_question("## Done\n- x → y\n").is_none());
        let question = fixer_question(
            "## Question\n- **Now:** n\n- **Question:** Which?\n- **Options:**\n  - **A:** a — x\n  - **B:** b — y\n",
        )
        .unwrap();
        assert_eq!(question.title, "Which?");
        assert_eq!(question.options.len(), 2);
    }

    #[test]
    fn requirement_ids_are_strict() {
        assert!(is_requirement("R12"));
        assert!(!is_requirement("R"));
        assert!(!is_requirement("Rules"));
    }
}
