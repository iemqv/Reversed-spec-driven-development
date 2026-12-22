mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use sha2::Digest as _;

use common::{BIN, Fixture, git, json, read, write};

const MATCHES: &str = r#"{"matches": [
  {"item": 1, "question": 1, "type": "full", "reading": "strict", "reason": "retention"},
  {"item": 2, "question": 3, "type": "partial", "reading": "strict", "reason": "ring reuse"},
  {"item": 3, "question": 2, "type": "partial", "reading": "lenient", "reason": "purge"}
]}"#;

const REVIEW: &str = "## Decisions to confirm\n\n### 1. Retention period\n- **Now:** keeps data forever (`src/app.txt:1`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** forever — k\n  - **A:** 30 days — a\n\n### 2. Who may purge\n- **Now:** anyone (`src/app.txt:1`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** anyone — k\n  - **A:** admins — a\n\n## Noticed, not asked\n- Ring numbers are reused after deletion.\n\n## Core of the change\n- [open, asked 1] data is kept forever\n";

fn setup(f: &Fixture) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    git(&f.rsdd, &["tag", "rsdd-reviewer-v1"]);
    write(
        &f.rsdd.join("skills/rsdd/agents/reviewer.md"),
        "# reviewer two layers\nTask: `{{TASK_FILE}}`\nDiff: `{{DIFF_FILE}}`\nRepository: `{{REPO_DIR}}`\n",
    );
    let base = f.tmp.path().canonicalize().unwrap();
    let inputs = base.join("offline-inputs");
    write(&inputs.join("tasks/t01/task.md"), "Add retention.\n");
    write(&inputs.join("tasks/t01/rsdd.diff"), "+retention\n");
    write(&inputs.join("tasks/t01/reviewer-v1.md"), "old output\n");
    let reference = base.join("offline-reference");
    write(
        &reference.join("t01.md"),
        "1. Retention period\n2. Ring reuse\n3. Who may purge\n4. Export format\n",
    );
    f.respond("reviewer.md", REVIEW);
    f.respond("match.md", MATCHES);
    (inputs, reference, base.join("offline-out"))
}

fn offline(f: &Fixture, inputs: &Path, reference: &Path, out: &Path, extra: &[&str]) -> String {
    let runs = if extra.contains(&"--runs") {
        &[][..]
    } else {
        &["--runs", "2"][..]
    };
    let output = Command::new(BIN)
        .arg("offline")
        .arg("--inputs")
        .arg(inputs)
        .arg("--reference")
        .arg(reference)
        .arg("--out")
        .arg(out)
        .arg("--rsdd-repo")
        .arg(&f.rsdd)
        .arg("--bin")
        .arg(&f.fake)
        .args(["--model", "test-model", "--jobs", "2"])
        .args(runs)
        .args(extra)
        .env("XDG_CACHE_HOME", &f.cache)
        .env("FAKE_CLAUDE_LOG", &f.log)
        .env("FAKE_RESPONSES", &f.responses)
        .env_remove("RSDD_EVAL_ROOT")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "offline failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

#[test]
fn offline_runs_both_versions_and_reports_without_leaking() {
    let f = Fixture::new();
    let (inputs, reference, out) = setup(&f);
    offline(&f, &inputs, &reference, &out, &[]);

    let calls = f.calls();
    let reviewers: Vec<_> = calls.iter().filter(|c| c["role"] == "reviewer").collect();
    let matchers: Vec<_> = calls.iter().filter(|c| c["role"] == "match").collect();
    assert_eq!(reviewers.len(), 4);
    assert_eq!(matchers.len(), 4);
    let v2 = reviewers
        .iter()
        .filter(|c| {
            c["prompt"]
                .as_str()
                .unwrap()
                .starts_with("# reviewer two layers")
        })
        .count();
    assert_eq!(v2, 2);
    let reference_text = reference.display().to_string();
    for call in &reviewers {
        let prompt = call["prompt"].as_str().unwrap();
        assert!(prompt.contains("not available: the repository is not on this machine"));
        assert!(!prompt.contains(&reference_text));
        assert!(!prompt.contains("reviewer-v1.md"));
        let args = call["args"].as_array().unwrap();
        assert!(args.iter().any(|a| a == "test-model"));
    }
    for call in &matchers {
        let prompt = call["prompt"].as_str().unwrap();
        assert!(!prompt.contains("v1") && !prompt.contains("v2"), "{prompt}");
    }

    let setup = json(&out.join("offline.json"));
    assert_eq!(setup["repository_access"], false);
    assert!(
        setup["briefs"]["v1"]["source"]
            .as_str()
            .unwrap()
            .starts_with("git rsdd-reviewer-v1")
    );
    let frozen: String = sha2::Sha256::digest(common::REVIEWER_BRIEF.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(setup["briefs"]["v1"]["sha256"], frozen.as_str());

    let review = json(&out.join("runs/t01/v2/01/review.json"));
    assert_eq!(review["questions"].as_array().unwrap().len(), 2);
    assert_eq!(
        review["noticed"][0],
        "Ring numbers are reused after deletion."
    );

    let report = read(&out.join("report.md"));
    assert!(report.contains("**Tasks 1–5 are now tuning data.**"));
    assert!(report.contains("**The reviewer had no access to the rest of the code.**"));
    assert!(
        report.contains("| v1 | 2.0 | 1.0 | 1.0 / 2.0 | 1.0 | 2.0 / 1.0 | 1.0 / 0.0 | 0.0 |"),
        "{report}"
    );
    assert!(
        report.contains("| 2. Ring reuse | Q 0/2 · N 2/2 | Q 0/2 · N 2/2 |"),
        "{report}"
    );

    // A second invocation keeps every finished run and starts no session.
    offline(&f, &inputs, &reference, &out, &[]);
    assert_eq!(f.calls().len(), calls.len());
    offline(&f, &inputs, &reference, &out, &["--report-only"]);
    assert_eq!(f.calls().len(), calls.len());
}

#[test]
fn offline_refuses_a_changed_brief_in_the_same_directory() {
    let f = Fixture::new();
    let (inputs, reference, out) = setup(&f);
    offline(&f, &inputs, &reference, &out, &["--runs", "1"]);
    write(
        &f.rsdd.join("skills/rsdd/agents/reviewer.md"),
        "# reviewer three\nTask: `{{TASK_FILE}}`\nDiff: `{{DIFF_FILE}}`\nRepository: `{{REPO_DIR}}`\n",
    );
    let output = Command::new(BIN)
        .args(["offline", "--inputs"])
        .arg(&inputs)
        .arg("--out")
        .arg(&out)
        .arg("--rsdd-repo")
        .arg(&f.rsdd)
        .arg("--bin")
        .arg(&f.fake)
        .env("XDG_CACHE_HOME", &f.cache)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("the v2 brief changed"));
    assert!(fs::metadata(out.join("runs/t01/v2/01/review.json")).is_ok());
}

#[test]
fn a_review_that_breaks_the_rules_is_sent_back_once() {
    let f = Fixture::new();
    let (inputs, reference, out) = setup(&f);
    f.respond("reviewer.md", "No questions here.\n");
    offline(
        &f,
        &inputs,
        &reference,
        &out,
        &["--runs", "1", "--versions", "v2"],
    );
    let resumes = f.calls().iter().filter(|c| c["role"] == "resume").count();
    assert_eq!(resumes, 1);
    let review = json(&out.join("runs/t01/v2/01/review.json"));
    assert_eq!(review["violations"].as_array().unwrap().len(), 1);
    assert_eq!(review["questions"].as_array().unwrap().len(), 2);
}
