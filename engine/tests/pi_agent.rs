mod common;

use std::fs;

use serde_json::json;

use common::{Fixture, json, read, write};

fn pi_fixture() -> Fixture {
    let fx = Fixture::with_agent("pi");
    let agent_dir = fx.tmp.path().join("user-pi");
    write(&agent_dir.join("auth.json"), "{}\n");
    fx.ok_with_pi_home(&agent_dir, &["freeze"]);
    fx
}

trait PiHome {
    fn ok_with_pi_home(&self, home: &std::path::Path, args: &[&str]) -> String;
}

impl PiHome for Fixture {
    fn ok_with_pi_home(&self, home: &std::path::Path, args: &[&str]) -> String {
        let output = self
            .command(args)
            .env("PI_CODING_AGENT_DIR", home)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "rsdd-eval {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    }
}

#[test]
fn pi_control_run_uses_an_isolated_agent_dir_and_json_mode() {
    let fx = pi_fixture();
    let freeze = json(&fx.root.join("freeze.json"));
    assert_eq!(freeze["agent"]["name"], "pi");
    assert_eq!(freeze["agent"]["version"], "1.10.0");
    for id in ["t1", "t2", "t3"] {
        fx.init(id, "HEAD");
    }
    let agent_dir = fx.tmp.path().join("user-pi");
    fx.ok_with_pi_home(&agent_dir, &["run", "t3", "control"]);

    let home = fx.staging("t3", "control", "control").join("home");
    let args = fx.args();
    let pairs = |a: &str, b: &str| args.windows(2).any(|w| w[0] == a && w[1] == b);
    assert!(args.contains(&"-p".to_string()));
    assert!(pairs("--mode", "json"));
    assert!(pairs("--provider", "openai"));
    assert!(pairs("--model", "test-model"));
    assert!(pairs("--thinking", "high"));
    assert!(pairs("--agent-dir", &home.display().to_string()));
    assert!(pairs(
        "--session-dir",
        &home.join("sessions").display().to_string()
    ));
    assert!(args.contains(&"--no-skills".to_string()));
    assert!(args.contains(&"--no-extensions".to_string()));
    assert!(args.contains(&"--".to_string()));
    assert!(home.join("auth.json").is_symlink());
    let env = read(&fx.log.join("env.txt"));
    assert!(!env.contains(&fx.root.display().to_string()));

    let run = json(&fx.task_dir("t3").join("runs/control/001/run.json"));
    assert_eq!(run["state"], "done");
    assert_eq!(run["agent"]["name"], "pi");
    assert_eq!(run["agent"]["provider"], "openai");
    let notes: Vec<&str> = run["sessions"][0]["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert!(
        notes.iter().any(|n| n.contains("no read-deny rules")),
        "{notes:?}"
    );
    let session_id = run["sessions"][0]["id"].as_str().unwrap();
    let raw = fx.task_dir("t3").join("runs/control/001/raw");
    assert!(read(&raw.join("session.control.jsonl")).contains(session_id));
    assert_eq!(
        read(&raw.join("output.control.md")),
        "## Decisions to confirm\n\n### 1. Retention\n"
    );

    fx.ok(&["collect", "t3", "control"]);
    let questions = json(&fx.task_dir("t3").join("runs/control/001/questions.json"));
    assert_eq!(questions["agent"], "pi");
    assert_eq!(questions["questions"][0]["text"], "### 1. Retention");
}

#[test]
fn pi_grill_and_rsdd_resume_use_pi_sessions() {
    let fx = pi_fixture();
    fx.respond(
        "grill.turns.json",
        r#"[["assistant", "Which store? Or both?"], ["user", "both"], ["assistant", "Done."]]"#,
    );
    fx.respond(
        "extract.md",
        r#"{"questions": [{"turn": 2, "text": "Which store?"}]}"#,
    );
    fx.respond(
        "reviewer.md",
        "## Decisions to confirm\n\n### 2. Wrong number\n- **Now:** x (`a.rs:1`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** k — k\n  - **A:** a — a\n",
    );
    fx.init("t1", "HEAD");
    let agent_dir = fx.tmp.path().join("user-pi");
    fx.ok_with_pi_home(&agent_dir, &["run", "t1", "grill"]);
    let home = fx.staging("t1", "grill", "grill").join("home");
    let args = fx.args();
    assert!(!args.contains(&"-p".to_string()));
    assert!(
        args.windows(2).any(
            |w| w[0] == "--skill" && w[1] == home.join("skills/grill-me").display().to_string()
        )
    );
    fx.ok_with_pi_home(&agent_dir, &["collect", "t1", "grill"]);
    let questions = json(&fx.task_dir("t1").join("runs/grill/001/questions.json"));
    assert_eq!(questions["questions"][0]["text"], "Which store?");
    assert_eq!(
        questions["questions"][0]["answered_at"],
        "2026-12-01T10:02:00.000Z"
    );

    fx.ok_with_pi_home(&agent_dir, &["run", "t1", "rsdd"]);
    let calls = fx.calls();
    let roles: Vec<&str> = calls.iter().map(|c| c["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["grill", "extract", "coder", "reviewer", "resume"]);
    assert_eq!(calls[4]["session"], calls[3]["session"]);
    let run = json(&fx.task_dir("t1").join("runs/rsdd/001/run.json"));
    assert_eq!(run["state"], "done");
    assert_eq!(run["sessions"][2]["id"], calls[3]["session"]);
    let sessions_dir = fx.staging("t1", "rsdd", "reviewer").join("home/sessions");
    let files: Vec<_> = fs::read_dir(&sessions_dir).unwrap().collect();
    assert_eq!(files.len(), 1);
    assert_eq!(
        run["violations"].as_array().unwrap().len(),
        1,
        "{}",
        json!(run["violations"])
    );
}

#[test]
fn pi_grill_leaves_out_questions_asked_through_a_tool() {
    let fx = pi_fixture();
    fx.respond(
        "grill.turns.json",
        r#"[["assistant", "Which store?"], ["user", "both"], ["ask_tool", "Archive old rows?"], ["tool_answer", "yes"], ["assistant", "Done."]]"#,
    );
    fx.respond(
        "extract.md",
        r#"{"questions": [{"turn": 2, "text": "Which store?"}]}"#,
    );
    fx.init("t1", "HEAD");
    let agent_dir = fx.tmp.path().join("user-pi");
    fx.ok_with_pi_home(&agent_dir, &["run", "t1", "grill"]);
    fx.ok_with_pi_home(&agent_dir, &["collect", "t1", "grill"]);
    let turns = read(
        &fx.staging("t1", "llm", "extract-grill-001")
            .join("inputs/turns.json"),
    );
    assert!(!turns.contains("Archive"), "{turns}");
    let transcript = read(&fx.task_dir("t1").join("runs/grill/001/transcript.jsonl"));
    assert!(!transcript.contains("Archive"), "{transcript}");
    assert!(!transcript.contains("\"yes\""), "{transcript}");
}
