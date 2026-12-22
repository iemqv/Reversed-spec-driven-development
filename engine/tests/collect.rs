mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde_json::json;

use common::{Fixture, json};

const CONTROL_OUTPUT: &str = "Intro.\n\n## Decisions to confirm\n\n### 1. Retention period\n- **Default:** forever.\n- **Question:** How long?\n\n### 2. Purge rights\n- **Default:** anyone.\n\n## Notes\n### 3. Not a question\n";

#[test]
fn collect_control_parses_numbered_sections_verbatim() {
    let fx = Fixture::new();
    fx.respond("control.md", CONTROL_OUTPUT);
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.init("t2", "HEAD");
    fx.init("t3", "HEAD");

    let err = fx.fails(&["collect", "t3", "control"]);
    assert!(err.contains("has not run yet"), "{err}");
    fx.ok(&["run", "t3", "control"]);
    let err = fx.fails(&["collect", "t3", "control", "--rerun"]);
    assert!(err.contains("only to the grill variant"), "{err}");
    fx.ok(&["collect", "t3", "control"]);

    let run_dir = fx.task_dir("t3").join("runs/control/001");
    let questions = json(&run_dir.join("questions.json"));
    assert_eq!(questions["schema"], 1);
    assert_eq!(questions["task"], "t3");
    assert_eq!(questions["agent_version"], "9.9.9 (Claude Code)");
    assert_eq!(questions["effort"], "high");
    assert!(questions["extraction"].is_null());
    let session_id = questions["sessions"][0]["id"].as_str().unwrap();
    assert_eq!(session_id.len(), 36);
    let list = questions["questions"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(
        list[0]["text"],
        "### 1. Retention period\n- **Default:** forever.\n- **Question:** How long?"
    );
    assert_eq!(list[0]["id"], "control-1");
    assert_eq!(list[0]["source"]["file"], "raw/output.control.md");
    assert_eq!(list[0]["source"]["lines"], json!([5, 7]));
    assert_eq!(list[1]["source"]["lines"], json!([9, 10]));
    assert!(list[1]["shown_at"].is_null());

    let transcript = fs::read_to_string(run_dir.join("transcript.jsonl")).unwrap();
    assert_eq!(transcript.lines().count(), 2);

    let status = fx.ok(&["status", "t3"]);
    assert!(
        status.contains("control: done (position 1), collected"),
        "{status}"
    );
    assert!(!status.contains("Retention"));
}

#[test]
fn collect_accepts_no_decisions_and_rejects_unparseable_output() {
    let fx = Fixture::new();
    fx.respond(
        "control.md",
        "## Decisions to confirm\n\nNo important decisions were found that the task left open.\n",
    );
    fx.ok(&["freeze"]);
    for id in ["t1", "t2", "t3"] {
        fx.init(id, "HEAD");
    }
    fx.ok(&["run", "t3", "control"]);
    fx.ok(&["collect", "t3", "control"]);
    let questions = json(&fx.task_dir("t3").join("runs/control/001/questions.json"));
    assert_eq!(questions["questions"], json!([]));

    fx.respond("control.md", "I have some thoughts but no format.\n");
    fx.ok(&["run", "t1", "control", "--out-of-order"]);
    let err = fx.fails(&["collect", "t1", "control"]);
    assert!(
        err.contains("no `## Decisions to confirm` section"),
        "{err}"
    );
    let run = json(&fx.task_dir("t1").join("runs/control/001/run.json"));
    assert_eq!(run["state"], "done");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order", "--retry"]);
    assert!(err.contains("has already run"), "{err}");
    assert!(
        !fx.task_dir("t1")
            .join("runs/control/001/questions.json")
            .exists()
    );
}

#[test]
fn control_with_more_than_five_questions_is_recorded_and_counted_in_full() {
    let fx = Fixture::new();
    let mut output = String::from("## Decisions to confirm\n");
    for n in 1..=6 {
        output.push_str(&format!("\n### {n}. Question {n}\n- **Question:** q{n}?\n"));
    }
    fx.respond("control.md", &output);
    fx.ok(&["freeze"]);
    for id in ["t1", "t2", "t3"] {
        fx.init(id, "HEAD");
    }
    fx.ok(&["run", "t3", "control"]);
    let run = json(&fx.task_dir("t3").join("runs/control/001/run.json"));
    assert_eq!(run["state"], "done");
    let violations = run["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1, "{violations:?}");
    assert!(
        violations[0]
            .as_str()
            .unwrap()
            .contains("6 questions; at most 5"),
        "{violations:?}"
    );
    fx.ok(&["collect", "t3", "control"]);
    let questions = json(&fx.task_dir("t3").join("runs/control/001/questions.json"));
    assert_eq!(questions["questions"].as_array().unwrap().len(), 6);
}

#[test]
fn collect_refuses_edited_raw_output() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    for id in ["t1", "t2", "t3"] {
        fx.init(id, "HEAD");
    }
    fx.ok(&["run", "t3", "control"]);
    let raw = fx.task_dir("t3").join("runs/control/001/raw");
    fs::set_permissions(&raw, fs::Permissions::from_mode(0o755)).unwrap();
    let output = raw.join("output.control.md");
    fs::set_permissions(&output, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&output, "## Decisions to confirm\n\n### 1. Forged\n").unwrap();
    let err = fx.fails(&["collect", "t3", "control"]);
    assert!(err.contains("output.control.md changed"), "{err}");
}

#[test]
fn status_points_to_collect_after_all_variants_ran() {
    let fx = Fixture::new();
    fx.respond(
        "grill.turns.json",
        r#"[["assistant", "Q?"], ["user", "A"]]"#,
    );
    fx.respond(
        "extract.md",
        r#"{"questions": [{"turn": 2, "text": "Q?"}]}"#,
    );
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.ok(&["run", "t1", "grill"]);
    fx.ok(&["run", "t1", "rsdd"]);
    fx.ok(&["run", "t1", "control"]);
    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("next: rsdd-eval collect t1 grill"),
        "{status}"
    );
    fx.ok(&["collect", "t1", "grill"]);
    fx.ok(&["collect", "t1", "rsdd"]);
    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("next: rsdd-eval collect t1 control"),
        "{status}"
    );
    fx.ok(&["collect", "t1", "control"]);
    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("next: rsdd-eval blind normalize t1"),
        "{status}"
    );
    assert_eq!(
        fx.manifest("t1")["actual_order"],
        json!(["grill", "rsdd", "control"])
    );
}
