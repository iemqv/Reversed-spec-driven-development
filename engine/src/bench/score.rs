//! Runs the visible and the hidden tests on a copy of a final repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use super::{Task, copy_tree};
use crate::agent::json_lines;
use crate::util::git;

/// Discovery and results of `python3 -m unittest`, written as JSON lines.
pub const RUNNER: &str = include_str!("runner.py");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Suite {
    pub passed: usize,
    /// Failed, broken or skipped tests with the end of their message.
    pub failed: BTreeMap<String, String>,
    pub timed_out: bool,
    /// The process ended before the suite did.
    pub incomplete: bool,
}

impl Suite {
    pub fn ok(&self) -> bool {
        self.passed > 0 && self.failed.is_empty() && !self.incomplete
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Score {
    pub requirements: BTreeMap<String, bool>,
    pub basic: bool,
    /// The repository's own tests as they were before the task.
    pub visible_original: Suite,
    /// The repository's own tests as the implementer left them.
    pub visible_final: Suite,
    pub hidden: Suite,
}

struct Outcome {
    name: String,
    ok: bool,
}

pub fn score(
    final_repo: &Path,
    bench_repo: &Path,
    task: &Task,
    work: &Path,
    timeout: Duration,
) -> Result<Score> {
    let run = |name: &str, original: bool, tests: Option<&Path>| {
        let copy = work.join(name);
        copy_tree(final_repo, &copy)?;
        if original {
            restore_tests(&copy, bench_repo)?;
        }
        run_suite(&copy, tests, &work.join(format!("{name}-log")), timeout)
    };
    let (visible_original, _) = run("original", true, None)?;
    let (visible_final, _) = run("final", false, None)?;
    let (hidden, outcomes) = run("hidden", false, Some(&task.hidden_tests))?;
    let passes = |prefix: &str| {
        let expected: BTreeSet<&String> = task
            .test_names
            .iter()
            .filter(|name| name.starts_with(prefix))
            .collect();
        !expected.is_empty()
            && expected.iter().all(|name| {
                let mut of_name = outcomes.iter().filter(|o| &o.name == *name).peekable();
                of_name.peek().is_some() && of_name.all(|o| o.ok)
            })
    };
    Ok(Score {
        requirements: task
            .requirements
            .keys()
            .map(|id| (id.clone(), passes(&format!("test_{}_", id.to_lowercase()))))
            .collect(),
        basic: passes("test_basic_"),
        visible_original,
        visible_final,
        hidden,
    })
}

fn is_test_file(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".py") && name.starts_with("test")
        || path
            .parent()
            .is_some_and(|dir| dir.iter().any(|part| part == "tests" || part == "test"))
}

/// Puts every test file back as it was in the original repository and removes
/// the added ones.
fn restore_tests(copy: &Path, bench_repo: &Path) -> Result<()> {
    let mut files = Vec::new();
    walk(copy, copy, &mut files)?;
    for file in files.iter().filter(|f| is_test_file(f)) {
        fs::remove_file(copy.join(file))?;
    }
    let listed = git(bench_repo, &["ls-tree", "-r", "--name-only", "-z", "HEAD"])?;
    for file in listed.split('\0').filter(|f| !f.is_empty()) {
        if !is_test_file(Path::new(file)) {
            continue;
        }
        let output = Command::new("git")
            .arg("-C")
            .arg(bench_repo)
            .args(["show", &format!("HEAD:{file}")])
            .output()?;
        if !output.status.success() {
            bail!("cannot read {file} from {}", bench_repo.display());
        }
        let target = copy.join(file);
        fs::create_dir_all(target.parent().context("no parent")?)?;
        fs::write(&target, output.stdout)?;
    }
    Ok(())
}

/// Relative paths of all files, without `.git`.
pub fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if entry.file_name() != ".git" {
                walk(root, &path, out)?;
            }
        } else {
            out.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    out.sort();
    Ok(())
}

fn run_suite(
    repo: &Path,
    hidden: Option<&Path>,
    log: &Path,
    timeout: Duration,
) -> Result<(Suite, Vec<Outcome>)> {
    fs::create_dir_all(log.join("home"))?;
    let results = log.join("results.jsonl");
    let (start, top) = match hidden {
        Some(dir) => (dir.display().to_string(), dir.display().to_string()),
        None => (".".to_string(), String::new()),
    };
    let mut child = Command::new("python3")
        .args(["-c", RUNNER, &start, &top])
        .arg(&results)
        .current_dir(repo)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", log.join("home"))
        .env("TMPDIR", log)
        .env("LANG", "C.UTF-8")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONHASHSEED", "0")
        .stdin(Stdio::null())
        .stdout(File::create(log.join("stdout"))?)
        .stderr(File::create(log.join("stderr"))?)
        .process_group(0)
        .spawn()
        .context("cannot run python3")?;
    let started = Instant::now();
    let mut timed_out = false;
    while child.try_wait()?.is_none() {
        if started.elapsed() > timeout {
            timed_out = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // Also ends what the tests left running.
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{}", child.id())])
        .stderr(Stdio::null())
        .status();
    child.wait()?;

    let mut suite = Suite {
        timed_out,
        incomplete: true,
        ..Suite::default()
    };
    let mut outcomes = Vec::new();
    for entry in json_lines(&fs::read(&results).unwrap_or_default()) {
        if entry["done"] == true {
            suite.incomplete = false;
            continue;
        }
        let id = entry["id"].as_str().unwrap_or_default().to_string();
        let status = entry["status"].as_str().unwrap_or_default();
        let ok = status == "ok";
        outcomes.push(Outcome {
            name: id.rsplit('.').next().unwrap_or_default().to_string(),
            ok,
        });
        if ok {
            suite.passed += 1;
        } else {
            let detail = entry["detail"].as_str().unwrap_or_default().trim();
            suite.failed.insert(id, format!("{status}: {detail}"));
        }
    }
    if suite.incomplete && !timed_out {
        let error = fs::read_to_string(log.join("stderr")).unwrap_or_default();
        let tail: String = error.chars().rev().take(1000).collect();
        suite.failed.insert(
            "(process)".to_string(),
            tail.chars().rev().collect::<String>(),
        );
    }
    Ok((suite, outcomes))
}
