mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde_json::json;

use common::{Fixture, git, json, read};

fn rsdd_fixture(files: serde_json::Value) -> Fixture {
    let fx = Fixture::new();
    fx.respond("coder.files.json", &files.to_string());
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.init("t2", "HEAD");
    fx
}

#[test]
fn rsdd_runs_coder_then_reviewer_on_the_captured_diff() {
    let fx = rsdd_fixture(json!({
        "src/app.txt": "v3\n",
        "src/new.rs": "fn main() {}\n"
    }));
    let out = fx.ok(&["run", "t2", "rsdd"]);
    assert!(out.contains("t2 rsdd: done"), "{out}");

    let worktree = fx.worktree("t2", "rsdd");
    let raw = fx.task_dir("t2").join("runs/rsdd/001/raw");
    let diff = read(&raw.join("rsdd.diff"));
    assert!(diff.contains("+v3"), "{diff}");
    assert!(diff.contains("+++ b/src/new.rs"), "{diff}");
    assert!(diff.contains("+fn main() {}"), "{diff}");
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]), "");
    assert_eq!(fs::metadata(&raw).unwrap().permissions().mode() & 0o222, 0);

    let calls = fx.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["role"], "coder");
    assert_eq!(calls[1]["role"], "reviewer");
    let coder_prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(coder_prompt.contains("Protected: none"));
    assert!(coder_prompt.contains(&format!("Repository: `{}`", worktree.display())));
    let reviewer_prompt = calls[1]["prompt"].as_str().unwrap();
    let staged_diff = fx.staging("t2", "rsdd", "reviewer").join("diff.patch");
    assert!(reviewer_prompt.contains(&format!("Diff: `{}`", staged_diff.display())));
    assert_eq!(read(&staged_diff), diff);
    assert!(!reviewer_prompt.contains(&fx.root.display().to_string()));
    for call in &calls {
        assert_eq!(call["cwd"], worktree.display().to_string());
    }

    let reviewer_home = fx.staging("t2", "rsdd", "reviewer").join("home");
    let settings = json(&reviewer_home.join("settings.json"));
    let deny: Vec<String> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let coder_staging = fx.staging("t2", "rsdd", "coder");
    assert!(
        deny.contains(&format!("Read(/{}/**)", coder_staging.display())),
        "{deny:?}"
    );
    assert!(deny.contains(&format!("Read(/{}/**)", fx.root.display())));

    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "done");
    assert_eq!(run["violations"], json!([]));
    let roles: Vec<&str> = run["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["coder", "reviewer"]);
    let manifest = fx.manifest("t2");
    assert!(manifest["files"]["runs/rsdd/001/raw/rsdd.diff"].is_string());
    assert!(manifest["files"]["runs/rsdd/001/raw/output.reviewer.md"].is_string());
    assert_eq!(manifest["runs"]["rsdd"]["attempts"][0]["state"], "done");

    let status = fx.ok(&["status", "t2"]);
    assert!(
        status.contains("next: rsdd-eval run t2 control"),
        "{status}"
    );
}

#[test]
fn comments_in_the_coder_diff_wait_for_the_human_and_continue() {
    let fx = rsdd_fixture(json!({
        "src/lib.rs": "// chosen because it is simple\nfn a() {}\n"
    }));
    let out = fx.ok(&["run", "t2", "rsdd"]);
    assert!(out.contains("waiting for the human: comments"), "{out}");
    assert!(out.contains("src/lib.rs:1: // chosen"), "{out}");
    assert_eq!(fx.calls().len(), 1);

    let manifest = fx.manifest("t2");
    assert_eq!(
        manifest["runs"]["rsdd"]["attempts"][0]["state"],
        "needs-human"
    );
    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "needs-human");
    assert_eq!(run["pending"]["kind"], "comments");

    let status = fx.ok(&["status", "t2"]);
    assert!(status.contains("rsdd: waiting for the human"), "{status}");
    assert!(
        status.contains("next: rsdd-eval run t2 rsdd --continue"),
        "{status}"
    );
    let err = fx.fails(&["run", "t2", "rsdd"]);
    assert!(err.contains("--continue or --abort"), "{err}");
    let err = fx.fails(&["run", "t2", "rsdd", "--retry"]);
    assert!(err.contains("--continue or --abort"), "{err}");
    let err = fx.fails(&["run", "t2", "control", "--continue"]);
    assert!(err.contains("not waiting for the human"), "{err}");

    let out = fx.ok(&["run", "t2", "rsdd", "--continue"]);
    assert!(out.contains("t2 rsdd: done"), "{out}");
    let calls = fx.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["role"], "reviewer");

    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "done");
    assert!(run["pending"].is_null());
    assert_eq!(run["human"][0]["action"], "continue");
    assert_eq!(run["human"][0]["about"], "comments");
    assert_eq!(run["sessions"].as_array().unwrap().len(), 2);
    let raw = fx.task_dir("t2").join("runs/rsdd/001/raw");
    assert_eq!(fs::metadata(&raw).unwrap().permissions().mode() & 0o222, 0);
    assert_eq!(
        fx.manifest("t2")["runs"]["rsdd"]["attempts"][0]["state"],
        "done"
    );
}

#[test]
fn continue_refuses_a_changed_worktree_and_abort_fails_the_run() {
    let fx = rsdd_fixture(json!({ "src/lib.py": "x = 1  # tuned by hand\n" }));
    fx.ok(&["run", "t2", "rsdd"]);
    fs::write(fx.worktree("t2", "rsdd").join("src/lib.py"), "x = 2\n").unwrap();
    let err = fx.fails(&["run", "t2", "rsdd", "--continue"]);
    assert!(err.contains("no longer matches"), "{err}");
    assert_eq!(fx.calls().len(), 1);

    let err = fx.fails(&["run", "t2", "rsdd", "--abort"]);
    assert!(err.contains("aborted by the human"), "{err}");
    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "failed");
    assert_eq!(run["human"][0]["action"], "abort");
    assert_eq!(
        fx.manifest("t2")["runs"]["rsdd"]["attempts"][0]["state"],
        "failed"
    );
    let status = fx.ok(&["status", "t2"]);
    assert!(
        status.contains("next: rsdd-eval run t2 rsdd --retry"),
        "{status}"
    );
}

#[test]
fn reviewer_breaking_the_rules_is_sent_back_once() {
    let fx = rsdd_fixture(json!({ "src/app.txt": "v3\n" }));
    fx.respond(
        "reviewer.md",
        "## Decisions to confirm\n\n### 1. Retention\n- **Now:** keeps data forever.\n- **Risk:** growth.\n- **Question:** How long?\n- **Options:**\n  - **Keep:** forever — x\n  - **A:** 30 days — y\n  - **C:** 60 days — z\n",
    );
    fx.ok(&["run", "t2", "rsdd"]);
    let calls = fx.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2]["role"], "resume");
    let reviewer_session = calls[1]["session"].as_str().unwrap();
    let args: Vec<&str> = calls[2]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    assert!(args.windows(2).any(|w| w == ["--resume", reviewer_session]));
    let resume_prompt = calls[2]["prompt"].as_str().unwrap();
    assert!(resume_prompt.contains("path:line"), "{resume_prompt}");
    assert!(resume_prompt.contains("**C:**"), "{resume_prompt}");

    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "done");
    let violations = run["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(violations[0].as_str().unwrap().contains("sent back once"));
    let roles: Vec<&str> = run["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["coder", "reviewer", "reviewer-resume"]);
    assert_eq!(run["sessions"][2]["mode"], "resume");
    assert_eq!(run["sessions"][2]["id"], reviewer_session);

    fx.ok(&["collect", "t2", "rsdd"]);
    let questions = json(&fx.task_dir("t2").join("runs/rsdd/001/questions.json"));
    assert_eq!(questions["questions"].as_array().unwrap().len(), 2);
    assert_eq!(
        questions["questions"][0]["source"]["file"],
        "raw/output.reviewer-resume.md"
    );
}

#[test]
fn blocked_coder_fails_the_run_without_a_review() {
    let fx = rsdd_fixture(json!({}));
    fx.respond("coder.md", "blocked: src/app.txt is protected");
    let err = fx.fails(&["run", "t2", "rsdd"]);
    assert!(err.contains("the coder replied `blocked"), "{err}");
    assert_eq!(fx.calls().len(), 1);
    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "failed");
    assert!(
        fx.task_dir("t2")
            .join("runs/rsdd/001/raw/rsdd.diff")
            .is_file()
    );
}

#[test]
fn reviewer_asking_more_than_five_is_recorded_and_counted_in_full() {
    let fx = rsdd_fixture(json!({ "src/app.txt": "v3\n" }));
    let mut review = String::from("## Decisions to confirm\n");
    for n in 1..=6 {
        review.push_str(&format!(
            "\n### {n}. Decision {n}\n- **Now:** x (`src/app.txt:1`).\n- **Risk:** r\n- **Question:** q{n}?\n- **Options:**\n  - **Keep:** k — k\n  - **A:** a — a\n"
        ));
    }
    fx.respond("reviewer.md", &review);
    fx.respond("resume.md", &review);
    fx.ok(&["run", "t2", "rsdd"]);
    let run = json(&fx.task_dir("t2").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "done");
    let violations: Vec<&str> = run["violations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(violations[1].contains("still breaks"), "{violations:?}");
    assert!(
        violations[1].contains("6 questions; at most 5"),
        "{violations:?}"
    );

    fx.ok(&["collect", "t2", "rsdd"]);
    let questions = json(&fx.task_dir("t2").join("runs/rsdd/001/questions.json"));
    assert_eq!(questions["questions"].as_array().unwrap().len(), 6);
}
