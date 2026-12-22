mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde_json::json;

use common::{Fixture, git, json, read, write};

const TURNS: &str = r#"[
  ["assistant", "Let us start.\n\n1. How long should data be kept? I recommend 30 days.\n2. Who may purge it?"],
  ["user", "90 days; admins only"],
  ["assistant", "Should purged data be archived first?"],
  ["user", "yes"],
  ["assistant", "Thanks, the tree is done."]
]"#;

const GOOD_EXTRACT: &str = r#"Here you go:
```json
{"questions": [
  {"turn": 4, "text": "Should purged data be archived first?"},
  {"turn": 2, "text": "2. Who may purge it?"},
  {"turn": 2, "text": "1. How long should data be kept? I recommend 30 days."}
]}
```"#;

fn grill_fixture() -> Fixture {
    let fx = Fixture::new();
    fx.respond("grill.turns.json", TURNS);
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx
}

#[test]
fn grill_runs_interactively_with_only_the_grill_skills() {
    let fx = grill_fixture();
    let out = fx.ok(&["run", "t1", "grill"]);
    assert!(out.contains("t1 grill: done"), "{out}");

    let worktree = fx.worktree("t1", "grill");
    let calls = fx.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["headless"], false);
    assert_eq!(calls[0]["cwd"], worktree.display().to_string());
    let args = fx.args();
    assert!(!args.contains(&"-p".to_string()));
    assert!(args.windows(2).any(|w| w == ["--model", "test-model"]));
    assert!(args.contains(&"--".to_string()));
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("# grill"), "{prompt}");
    assert!(!prompt.contains("For humans"));
    let staged_task = fx.staging("t1", "grill", "grill").join("task.md");
    assert!(prompt.contains(&staged_task.display().to_string()));

    let home = fx.staging("t1", "grill", "grill").join("home");
    let mut skills: Vec<String> = fs::read_dir(home.join("skills"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    skills.sort();
    assert_eq!(skills, ["grill-me", "grilling"]);
    assert!(home.join("skills/grilling/SKILL.md").is_file());

    let raw = fx.task_dir("t1").join("runs/grill/001/raw");
    assert!(raw.join("session.grill.jsonl").is_file());
    assert!(!raw.join("session.grill.stdout").exists());
    assert_eq!(
        read(&raw.join("output.grill.md")),
        "Thanks, the tree is done."
    );
    let run = json(&fx.task_dir("t1").join("runs/grill/001/run.json"));
    assert_eq!(run["state"], "done");
    assert_eq!(run["sessions"][0]["mode"], "interactive");
    assert!(run["sessions"][0]["stdout"].is_null());
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]), "");
}

#[test]
fn grill_refuses_moved_or_missing_skills() {
    let fx = grill_fixture();
    write(
        &fx.skills.join("skills/productivity/grilling/SKILL.md"),
        "changed\n",
    );
    let err = fx.fails(&["run", "t1", "grill"]);
    assert!(err.contains("uncommitted changes"), "{err}");
    git(&fx.skills, &["commit", "-q", "-am", "moved"]);
    let err = fx.fails(&["run", "t1", "grill"]);
    assert!(err.contains("not at the frozen commit"), "{err}");
    assert!(fx.calls().is_empty());

    let other = Fixture::new();
    let toml = read(&other.root.join("eval.toml"));
    let toml: String = toml
        .lines()
        .filter(|l| !l.starts_with("grill_skills"))
        .map(|l| format!("{l}\n"))
        .collect();
    write(&other.root.join("eval.toml"), &toml);
    other.ok(&["freeze"]);
    other.init("t1", "HEAD");
    let err = other.fails(&["run", "t1", "grill"]);
    assert!(err.contains("no grill_skills"), "{err}");
}

#[test]
fn collect_grill_extracts_verbatim_questions_with_timestamps() {
    let fx = grill_fixture();
    fx.ok(&["run", "t1", "grill"]);
    fx.respond("extract.md", GOOD_EXTRACT);
    let out = fx.ok(&["collect", "t1", "grill"]);
    assert!(out.contains("collected"), "{out}");

    let calls = fx.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1]["role"], "extract");
    let staging = fx.staging("t1", "llm", "extract-grill-001");
    assert_eq!(
        calls[1]["cwd"],
        staging.join("inputs").display().to_string()
    );
    let turns = json(&staging.join("inputs/turns.json"));
    assert_eq!(
        turns,
        json!([
            {"turn": 2, "text": "Let us start.\n\n1. How long should data be kept? I recommend 30 days.\n2. Who may purge it?"},
            {"turn": 4, "text": "Should purged data be archived first?"}
        ])
    );

    let run_dir = fx.task_dir("t1").join("runs/grill/001");
    let questions = json(&run_dir.join("questions.json"));
    assert_eq!(questions["variant"], "grill");
    assert_eq!(questions["run"], "runs/grill/001");
    assert_eq!(questions["model"], "test-model");
    assert_eq!(questions["agent"], "claude");
    assert_eq!(questions["extraction"]["attempt"], 1);
    assert_eq!(questions["sessions"][0]["role"], "grill");
    let list = questions["questions"].as_array().unwrap();
    let texts: Vec<&str> = list.iter().map(|q| q["text"].as_str().unwrap()).collect();
    assert_eq!(
        texts,
        [
            "1. How long should data be kept? I recommend 30 days.",
            "2. Who may purge it?",
            "Should purged data be archived first?"
        ]
    );
    assert_eq!(list[0]["id"], "grill-1");
    assert_eq!(list[2]["rank"], 3);
    assert_eq!(list[0]["shown_at"], "2026-12-01T10:01:00.000Z");
    assert_eq!(list[0]["answered_at"], "2026-12-01T10:02:00.000Z");
    assert_eq!(list[2]["source"]["file"], "transcript.jsonl");
    assert_eq!(list[2]["source"]["lines"], json!([4, 4]));

    let transcript = read(&run_dir.join("transcript.jsonl"));
    let lines: Vec<serde_json::Value> = transcript
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[3]["text"], "Should purged data be archived first?");
    assert_eq!(lines[3]["session"], "grill");

    let llm = fx.task_dir("t1").join("llm/extract-grill/001");
    for name in ["prompt.md", "output.md", "session.stdout", "meta.json"] {
        assert!(llm.join(name).is_file(), "{name}");
    }
    assert_eq!(fs::metadata(&llm).unwrap().permissions().mode() & 0o222, 0);
    let meta = json(&llm.join("meta.json"));
    assert_eq!(meta["state"], "done");
    assert_eq!(meta["input"], "runs/grill/001");
    assert_eq!(meta["model"], "test-model");
    assert!(meta["session"]["id"].is_string());
    let manifest = fx.manifest("t1");
    assert_eq!(manifest["llm"]["extract-grill"][0]["state"], "done");
    assert!(manifest["files"]["llm/extract-grill/001/output.md"].is_string());

    fx.ok(&["collect", "t1", "grill"]);
    assert_eq!(fx.calls().len(), 2);
    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("grill: done (position 1), collected"),
        "{status}"
    );
    assert!(!status.contains("purge"));
}

#[test]
fn rejected_extraction_needs_rerun_and_keeps_the_old_attempt() {
    let fx = grill_fixture();
    fx.ok(&["run", "t1", "grill"]);
    fx.respond(
        "extract.md",
        r#"{"questions": [{"turn": 2, "text": "How long should data be stored?"}]}"#,
    );
    let err = fx.fails(&["collect", "t1", "grill"]);
    assert!(err.contains("not a verbatim substring"), "{err}");
    assert!(err.contains("--rerun"), "{err}");
    assert!(
        !fx.task_dir("t1")
            .join("runs/grill/001/questions.json")
            .exists()
    );
    assert_eq!(
        fx.manifest("t1")["llm"]["extract-grill"][0]["state"],
        "rejected"
    );

    let err = fx.fails(&["collect", "t1", "grill"]);
    assert!(err.contains("was rejected"), "{err}");
    assert_eq!(fx.calls().len(), 2);

    fx.respond("extract.md", GOOD_EXTRACT);
    fx.ok(&["collect", "t1", "grill", "--rerun"]);
    let manifest = fx.manifest("t1");
    let attempts = manifest["llm"]["extract-grill"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[1]["dir"], "llm/extract-grill/002");
    assert_eq!(attempts[1]["state"], "done");
    assert!(
        fx.task_dir("t1")
            .join("llm/extract-grill/001/output.md")
            .is_file()
    );
    let questions = json(&fx.task_dir("t1").join("runs/grill/001/questions.json"));
    assert_eq!(questions["extraction"]["attempt"], 2);
    assert_eq!(questions["questions"].as_array().unwrap().len(), 3);

    let err = fx.fails(&["collect", "t1", "control", "--rerun"]);
    assert!(err.contains("has not run yet"), "{err}");
}

const TOOL_TURNS: &str = r#"[
  ["assistant", "Which database should it use?"],
  ["user", "postgres"],
  ["ask_tool", "Should old rows be archived?"],
  ["tool_answer", "yes"],
  ["assistant", "Who may purge data?"],
  ["user", "admins"],
  ["assistant", "Done."]
]"#;

#[test]
fn questions_asked_through_a_tool_are_not_counted() {
    let fx = Fixture::new();
    fx.respond("grill.turns.json", TOOL_TURNS);
    fx.respond(
        "extract.md",
        r#"{"questions": [{"turn": 2, "text": "Which database should it use?"}, {"turn": 4, "text": "Who may purge data?"}]}"#,
    );
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.ok(&["run", "t1", "grill"]);
    fx.ok(&["collect", "t1", "grill"]);

    let turns = read(
        &fx.staging("t1", "llm", "extract-grill-001")
            .join("inputs/turns.json"),
    );
    assert!(!turns.contains("archived"), "{turns}");
    assert!(!turns.contains("\"yes\""), "{turns}");
    let run_dir = fx.task_dir("t1").join("runs/grill/001");
    let transcript = read(&run_dir.join("transcript.jsonl"));
    assert!(!transcript.contains("archived"), "{transcript}");
    let questions = json(&run_dir.join("questions.json"));
    assert_eq!(questions["questions"].as_array().unwrap().len(), 2);
}

#[test]
fn a_partial_grill_interview_is_done_and_cannot_be_retried() {
    let fx = grill_fixture();
    let output = fx
        .command(&["run", "t1", "grill"])
        .env("FAKE_CLAUDE_FAIL", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let run = json(&fx.task_dir("t1").join("runs/grill/001/run.json"));
    assert_eq!(run["state"], "done");
    assert_eq!(run["sessions"][0]["exit_code"], 1);
    assert_eq!(run["sessions"][0]["is_error"], false);

    let err = fx.fails(&["run", "t1", "grill", "--retry"]);
    assert!(err.contains("has already run"), "{err}");
    assert_eq!(fx.calls().len(), 1);
}
