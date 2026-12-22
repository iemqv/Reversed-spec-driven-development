mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::{Fixture, read, write};

const TURNS: &str = r#"[
  ["assistant", "1. How long should data be kept?\n2. Should purged data be archived first?"],
  ["user", "90 days; yes"],
  ["assistant", "Thanks."]
]"#;

const EXTRACT: &str = r#"{"questions": [
  {"turn": 2, "text": "1. How long should data be kept?"},
  {"turn": 2, "text": "2. Should purged data be archived first?"}
]}"#;

const CONTROL: &str =
    "## Decisions to confirm\n\n### 1. Retention period\n- **Question:** How long?\n";

fn published() -> Fixture {
    let fx = Fixture::new();
    fx.respond("grill.turns.json", TURNS);
    fx.respond("extract.md", EXTRACT);
    fx.respond("control.md", CONTROL);
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    for variant in ["grill", "rsdd", "control"] {
        fx.ok(&["run", "t1", variant]);
        fx.ok(&["collect", "t1", variant]);
    }
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    fx
}

fn marks_path(fx: &Fixture) -> std::path::PathBuf {
    fx.task_dir("t1").join("public/marks.md")
}

#[test]
fn mark_refuses_before_publish_and_within_24_hours_of_the_last_answer() {
    let fx = published();
    let err = fx.fails(&["mark", "t1", "--no-wait"]);
    assert!(err.contains("not published"), "{err}");
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    let err = fx.fails(&["mark", "t1"]);
    assert!(
        err.contains("24 hours after the last recorded answer"),
        "{err}"
    );
    assert!(err.contains("--no-wait"), "{err}");
    let err = fx.fails(&["mark", "t1", "--lock"]);
    assert!(err.contains("question 1 has no mark"), "{err}");
}

#[test]
fn mark_asks_each_question_saves_progress_and_locks() {
    let fx = published();
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    let blind = read(&fx.task_dir("t1").join("public/blind.md"));

    let output = fx.with_stdin(&["mark", "t1", "--no-wait"], "i\nmaybe\nn\nq\n");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Question 1 (1 of 4 left to mark)"),
        "{stdout}"
    );
    assert!(stdout.contains("Answer i, n or q."), "{stdout}");
    assert!(stdout.contains("2 marked now, 2 of 4 marked"), "{stdout}");
    assert!(
        !stdout.contains("grill") && !stdout.contains("rsdd-"),
        "{stdout}"
    );
    let first = blind.split("\n## 1\n").nth(1).unwrap();
    let first = first.split("\n## 2\n").next().unwrap().trim();
    assert!(stdout.contains(first), "{stdout}");

    let marks = read(&marks_path(&fx));
    assert!(
        marks.contains("1: important\n2: not important\n3:\n4:\n"),
        "{marks}"
    );

    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("marks: 2 of 4"), "{status}");

    let err = fx.fails(&["mark", "t1", "--lock"]);
    assert!(err.contains("question 3 has no mark"), "{err}");
    assert!(err.contains("question 4 has no mark"), "{err}");

    let output = fx.with_stdin(&["mark", "t1"], "important\nnot important\n");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Question 3 (1 of 2 left to mark)"),
        "{stdout}"
    );
    assert!(stdout.contains("--lock"), "{stdout}");

    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("next: rsdd-eval mark t1 --lock"),
        "{status}"
    );

    let out = fx.ok(&["mark", "t1", "--lock"]);
    assert!(
        out.contains("4 questions, 2 important, 2 not important"),
        "{out}"
    );
    let manifest = fx.manifest("t1");
    let marking = &manifest["marking"];
    assert_eq!(marking["no_wait"], true);
    assert_eq!(marking["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(marking["lock"]["rater_kind"], "human");
    assert_eq!(marking["lock"]["no_wait"], true);
    assert!(marking["last_answer_at"].is_string());
    assert_eq!(
        manifest["files"]["public/marks.md"],
        marking["lock"]["sha256"]
    );
    let mode = fs::metadata(marks_path(&fx)).unwrap().permissions().mode();
    assert_eq!(mode & 0o222, 0);

    let err = fx.fails(&["mark", "t1", "--no-wait"]);
    assert!(err.contains("locked"), "{err}");
    let err = fx.fails(&["mark", "t1", "--lock"]);
    assert!(err.contains("locked"), "{err}");
    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("marks: locked"), "{status}");
}

#[test]
fn lock_validates_hand_filled_marks() {
    let fx = published();
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    let path = marks_path(&fx);

    write(
        &path,
        "# Marks\n\nrater.kind: human\n\n1: important\n1: not important\n2: maybe\n3: Not Important\n9: important\n",
    );
    let err = fx.fails(&["mark", "t1", "--lock", "--no-wait"]);
    assert!(
        err.contains("question 1 has more than one mark line"),
        "{err}"
    );
    assert!(err.contains("question 2 has the mark `maybe`"), "{err}");
    assert!(err.contains("question 4 has no mark"), "{err}");
    assert!(err.contains("there is no blind question 9"), "{err}");
    assert!(!err.contains("question 3"), "{err}");

    write(
        &path,
        "1: important\n2: important\n3: not important\n4: important\n",
    );
    let err = fx.fails(&["mark", "t1", "--lock", "--no-wait"]);
    assert!(err.contains("rater.kind"), "{err}");

    write(
        &path,
        "rater.kind: human\n1: important\n2: important\n3: not important\n4: important\n",
    );
    let err = fx.fails(&["mark", "t1", "--lock"]);
    assert!(err.contains("24 hours"), "{err}");
    let out = fx.ok(&["mark", "t1", "--lock", "--no-wait"]);
    assert!(out.contains("3 important, 1 not important"), "{out}");
}

#[test]
fn mark_refuses_an_edited_blind_view() {
    let fx = published();
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    let blind = fx.task_dir("t1").join("public/blind.md");
    fs::set_permissions(&blind, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&blind, "# forged\n").unwrap();
    let err = fx.fails(&["mark", "t1", "--no-wait"]);
    assert!(err.contains("public/blind.md changed"), "{err}");
}
