mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use serde_json::Value;

use common::{BIN, Fixture, git, write};

#[test]
fn refuses_without_root() {
    let output = Command::new(BIN)
        .args(["status", "t1"])
        .env_remove("RSDD_EVAL_ROOT")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no evaluation root"));
}

#[test]
fn freeze_records_setup_and_refuses_twice() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let freeze: Value =
        serde_json::from_str(&fs::read_to_string(fx.root.join("freeze.json")).unwrap()).unwrap();
    assert_eq!(freeze["model"], "test-model");
    assert_eq!(freeze["effort"], "high");
    assert_eq!(freeze["agent"]["name"], "claude");
    assert_eq!(freeze["agent"]["version"], "9.9.9 (Claude Code)");
    assert_eq!(freeze["rsdd_commit"], git(&fx.rsdd, &["rev-parse", "HEAD"]));
    assert_eq!(freeze["files"].as_object().unwrap().len(), 13);
    assert_eq!(
        freeze["grill_skills"]["commit"],
        git(&fx.skills, &["rev-parse", "HEAD"])
    );
    assert!(fx.fails(&["freeze"]).contains("already exists"));
}

#[test]
fn freeze_refuses_root_inside_rsdd_repo() {
    let fx = Fixture::new();
    let inner = fx.rsdd.join("eval-root");
    fs::create_dir_all(&inner).unwrap();
    fs::copy(fx.root.join("eval.toml"), inner.join("eval.toml")).unwrap();
    let output = Command::new(BIN)
        .arg("--root")
        .arg(&inner)
        .arg("freeze")
        .env("XDG_CACHE_HOME", &fx.cache)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("inside the RSDD repository"));
}

#[test]
fn init_refuses_missing_or_empty_reference() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let repo = fx.repo.display().to_string();
    let task = fx.input("task.md");
    let empty = fx.input("empty.md");
    let missing = fx.input("missing.md");
    let err = fx.fails(&[
        "init",
        "t1",
        "--repo",
        &repo,
        "--base",
        "HEAD",
        "--task",
        &task,
        "--reference",
        &empty,
    ]);
    assert!(err.contains("is empty"), "{err}");
    let err = fx.fails(&[
        "init",
        "t1",
        "--repo",
        &repo,
        "--base",
        "HEAD",
        "--task",
        &task,
        "--reference",
        &missing,
    ]);
    assert!(err.contains("cannot read the reference list"), "{err}");
    assert!(!fx.task_dir("t1").exists());
}

#[test]
fn init_refuses_root_inside_target_repo() {
    let fx = Fixture::new();
    let inner = fx.repo.join("eval-root");
    fs::create_dir_all(&inner).unwrap();
    fs::copy(fx.root.join("eval.toml"), inner.join("eval.toml")).unwrap();
    let run = |args: &[&str]| {
        Command::new(BIN)
            .arg("--root")
            .arg(&inner)
            .args(args)
            .env("XDG_CACHE_HOME", &fx.cache)
            .output()
            .unwrap()
    };
    assert!(run(&["freeze"]).status.success());
    let repo = fx.repo.display().to_string();
    let task = fx.input("task.md");
    let reference = fx.input("reference.md");
    let output = run(&[
        "init",
        "t1",
        "--repo",
        &repo,
        "--base",
        "HEAD",
        "--task",
        &task,
        "--reference",
        &reference,
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("inside the target repository"));
}

#[test]
fn init_resolves_base_and_assigns_order() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let first = git(&fx.repo, &["rev-parse", "HEAD~1"]);
    fx.init("t1", "HEAD~1");
    fx.init("t2", "HEAD");
    let m1 = fx.manifest("t1");
    let m2 = fx.manifest("t2");
    assert_eq!(m1["source"]["base"], first.as_str());
    assert_eq!(m1["source"]["kind"], "repo");
    assert_eq!(m1["index"], 1);
    assert_eq!(m2["index"], 2);
    assert_eq!(
        m1["variant_order"],
        serde_json::json!(["grill", "rsdd", "control"])
    );
    assert_eq!(
        m2["variant_order"],
        serde_json::json!(["rsdd", "control", "grill"])
    );
    assert_eq!(
        fs::read_to_string(fx.task_dir("t1").join("sealed/reference.md")).unwrap(),
        "1. Retention period\n"
    );
    assert!(fx.task_dir("t1").join("public/task.md").is_file());
    assert!(!fx.task_dir("t1").join("public/reference.md").exists());
}

#[test]
fn control_run_records_raw_outputs_in_isolated_worktree() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD~1");
    let base = git(&fx.repo, &["rev-parse", "HEAD~1"]);

    let err = fx.fails(&["run", "t1", "control"]);
    assert!(err.contains("--out-of-order"), "{err}");

    let leak = format!("{}/secret", fx.root.display());
    let output = Command::new(BIN)
        .args(["run", "t1", "control", "--out-of-order"])
        .env("RSDD_EVAL_ROOT", &fx.root)
        .env("LEAKY_VAR", &leak)
        .env("XDG_CACHE_HOME", &fx.cache)
        .env("FAKE_CLAUDE_LOG", &fx.log)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let worktree = fx.worktree("t1", "control");
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]), "");
    assert_eq!(
        fs::read_to_string(fx.log.join("cwd.txt")).unwrap().trim(),
        worktree.display().to_string()
    );

    let prompt = fs::read_to_string(fx.log.join("prompt.txt")).unwrap();
    assert!(!prompt.contains("Header for humans"));
    assert!(!prompt.contains("{{"));
    assert!(prompt.contains(&format!("Repository: `{}`", worktree.display())));
    assert!(!prompt.contains(&fx.root.display().to_string()));
    let staged_task = fx
        .cache
        .join("rsdd-eval/staging/t1/control/control/task.md");
    assert!(prompt.contains(&staged_task.display().to_string()));
    assert_eq!(
        fs::read_to_string(&staged_task).unwrap(),
        "Add retention to the app.\n"
    );

    let env = fs::read_to_string(fx.log.join("env.txt")).unwrap();
    assert!(!env.contains("RSDD_EVAL_ROOT="));
    assert!(!env.contains("LEAKY_VAR="));
    assert!(!env.contains(&fx.root.display().to_string()));
    let home = fx.cache.join("rsdd-eval/staging/t1/control/control/home");
    assert!(env.contains(&format!("CLAUDE_CONFIG_DIR={}", home.display())));

    let args = fs::read_to_string(fx.log.join("args.txt")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.windows(2).any(|w| w == ["--model", "test-model"]));
    assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
    assert!(args.contains(&"-p"));

    let settings: Value =
        serde_json::from_str(&fs::read_to_string(home.join("settings.json")).unwrap()).unwrap();
    let deny: Vec<String> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    for path in [
        fx.root.clone(),
        fx.rsdd.clone(),
        fx.repo.clone(),
        fx.worktree("t1", "grill"),
        fx.worktree("t1", "rsdd"),
    ] {
        assert!(
            deny.contains(&format!("Read(/{}/**)", path.display())),
            "{deny:?}"
        );
    }
    assert!(
        !deny
            .iter()
            .any(|r| r.contains(&format!("{}/**", worktree.display())))
    );

    let raw = fx.task_dir("t1").join("runs/control/001/raw");
    for name in [
        "prompt.control.md",
        "output.control.md",
        "session.control.jsonl",
        "session.control.stdout",
        "session.control.stderr",
    ] {
        let meta = fs::metadata(raw.join(name)).unwrap();
        assert_eq!(meta.permissions().mode() & 0o222, 0, "{name} is writable");
    }
    assert_eq!(fs::metadata(&raw).unwrap().permissions().mode() & 0o222, 0);
    assert_eq!(
        fs::read_to_string(raw.join("prompt.control.md")).unwrap(),
        prompt
    );
    assert!(
        fs::read_to_string(raw.join("output.control.md"))
            .unwrap()
            .starts_with("## Decisions to confirm")
    );

    let run: Value = serde_json::from_str(
        &fs::read_to_string(fx.task_dir("t1").join("runs/control/001/run.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(run["state"], "done");
    assert_eq!(run["base_commit"], base.as_str());
    assert_eq!(run["model"], "test-model");
    assert_eq!(run["effort"], "high");
    assert_eq!(run["out_of_order"], true);
    assert_eq!(run["position"], 1);
    assert_eq!(run["agent"]["name"], "claude");
    assert_eq!(run["agent"]["version"], "9.9.9 (Claude Code)");
    assert_eq!(
        run["tool"]["rsdd_commit"],
        git(&fx.rsdd, &["rev-parse", "HEAD"])
    );
    assert_eq!(run["violations"], serde_json::json!([]));
    let session = &run["sessions"][0];
    assert_eq!(session["role"], "control");
    assert_eq!(session["exit_code"], 0);
    let session_id = session["id"].as_str().unwrap();
    assert_eq!(session_id.len(), 36);
    assert!(
        fs::read_to_string(raw.join("session.control.jsonl"))
            .unwrap()
            .contains(session_id)
    );

    let manifest = fx.manifest("t1");
    assert_eq!(manifest["runs"]["control"]["attempts"][0]["state"], "done");
    assert_eq!(
        manifest["runs"]["control"]["attempts"][0]["out_of_order"],
        true
    );
    assert_eq!(manifest["actual_order"], serde_json::json!(["control"]));
    assert_eq!(
        manifest["files"]["runs/control/001/raw/output.control.md"],
        session["output"]["sha256"]
    );

    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("control: done (position 1), out of order"),
        "{status}"
    );
    assert!(status.contains("next: rsdd-eval run t1 grill"), "{status}");
    assert!(!status.contains("Retention"));

    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("has already run"), "{err}");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order", "--retry"]);
    assert!(err.contains("has already run"), "{err}");
}

#[test]
fn control_runs_without_override_when_it_is_next() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.init("t2", "HEAD");
    fx.init("t3", "HEAD");
    assert_eq!(
        fx.manifest("t3")["variant_order"],
        serde_json::json!(["control", "grill", "rsdd"])
    );
    fx.ok(&["run", "t3", "control"]);
    assert_eq!(
        fx.manifest("t3")["runs"]["control"]["attempts"][0]["out_of_order"],
        false
    );
}

#[test]
fn run_records_worktree_changes_as_violation() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let output = Command::new(BIN)
        .arg("--root")
        .arg(&fx.root)
        .args(["run", "t1", "control", "--out-of-order"])
        .env("XDG_CACHE_HOME", &fx.cache)
        .env("FAKE_CLAUDE_LOG", &fx.log)
        .env("FAKE_CLAUDE_TOUCH", "new-file.txt")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("violation:"));
    let run: Value = serde_json::from_str(
        &fs::read_to_string(fx.task_dir("t1").join("runs/control/001/run.json")).unwrap(),
    )
    .unwrap();
    let violations = run["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1);
    assert!(violations[0].as_str().unwrap().contains("new-file.txt"));
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]), "");
}

fn run_control(fx: &Fixture, id: &str, extra: &[&str], fail: bool) -> Output {
    let mut command = Command::new(BIN);
    command
        .arg("--root")
        .arg(&fx.root)
        .args(["run", id, "control"])
        .args(extra)
        .env("XDG_CACHE_HOME", &fx.cache)
        .env("FAKE_CLAUDE_LOG", &fx.log)
        .env_remove("RSDD_EVAL_ROOT")
        .env_remove("FAKE_CLAUDE_TOUCH")
        .env_remove("FAKE_CLAUDE_VERSION");
    if fail {
        command.env("FAKE_CLAUDE_FAIL", "1");
    } else {
        command.env_remove("FAKE_CLAUDE_FAIL");
    }
    command.output().unwrap()
}

#[test]
fn run_marks_failed_agent_session() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let output = run_control(&fx, "t1", &["--out-of-order"], true);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("runs/control/001/run.json"));
    let manifest = fx.manifest("t1");
    assert_eq!(
        manifest["runs"]["control"]["attempts"][0]["state"],
        "failed"
    );
    assert!(
        fx.task_dir("t1")
            .join("runs/control/001/raw/output.control.md")
            .is_file()
    );
}

#[test]
fn failed_run_is_retried_as_new_attempt_and_old_raw_files_are_kept() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.init("t2", "HEAD");
    fx.init("t3", "HEAD");
    assert!(!run_control(&fx, "t3", &[], true).status.success());
    let old_output = fx
        .task_dir("t3")
        .join("runs/control/001/raw/output.control.md");
    let old_text = fs::read_to_string(&old_output).unwrap();

    let status = fx.ok(&["status", "t3"]);
    assert!(status.contains("control: failed (position 1)"), "{status}");
    assert!(
        status.contains("next: rsdd-eval run t3 control --retry"),
        "{status}"
    );

    let err = fx.fails(&["run", "t3", "control"]);
    assert!(err.contains("--retry"), "{err}");

    let output = run_control(&fx, "t3", &["--retry"], false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert_eq!(fs::read_to_string(&old_output).unwrap(), old_text);
    let new_raw = fx.task_dir("t3").join("runs/control/002/raw");
    assert!(
        fs::read_to_string(new_raw.join("output.control.md"))
            .unwrap()
            .starts_with("## Decisions to confirm")
    );
    let run: Value = serde_json::from_str(
        &fs::read_to_string(fx.task_dir("t3").join("runs/control/002/run.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(run["attempt"], 2);
    assert_eq!(run["state"], "done");
    assert_eq!(run["out_of_order"], false);

    let manifest = fx.manifest("t3");
    let attempts = manifest["runs"]["control"]["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["attempt"], 1);
    assert_eq!(attempts[0]["state"], "failed");
    assert_eq!(attempts[0]["dir"], "runs/control/001");
    assert_eq!(attempts[1]["attempt"], 2);
    assert_eq!(attempts[1]["state"], "done");
    assert_eq!(attempts[1]["dir"], "runs/control/002");
    assert_eq!(attempts[1]["position"], 2);
    assert_eq!(
        manifest["actual_order"],
        serde_json::json!(["control", "control"])
    );
    assert!(manifest["files"]["runs/control/002/raw/output.control.md"].is_string());

    let status = fx.ok(&["status", "t3"]);
    assert!(
        status.contains("control: done (position 2), attempt 2"),
        "{status}"
    );
    assert!(
        status.contains("next: rsdd-eval run t3 grill\n"),
        "{status}"
    );
    let err = fx.fails(&["run", "t3", "control", "--retry"]);
    assert!(err.contains("has already run"), "{err}");
}

#[test]
fn interrupted_run_is_retried_and_its_raw_dir_sealed() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.init("t2", "HEAD");
    assert!(
        run_control(&fx, "t1", &["--out-of-order"], false)
            .status
            .success()
    );

    let path = fx.task_dir("t1").join("task.json");
    let mut manifest = fx.manifest("t1");
    let attempt = &mut manifest["runs"]["control"]["attempts"][0];
    attempt["state"] = Value::from("running");
    attempt["ended_at"] = Value::Null;
    fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    let old_raw = fx.task_dir("t1").join("runs/control/001/raw");
    fs::set_permissions(&old_raw, fs::Permissions::from_mode(0o755)).unwrap();

    let err = fx.fails(&["run", "t2", "control", "--retry"]);
    assert!(err.contains("nothing to retry"), "{err}");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("did not finish"), "{err}");
    assert!(err.contains("--retry"), "{err}");

    let output = run_control(&fx, "t1", &["--out-of-order", "--retry"], false);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::metadata(&old_raw).unwrap().permissions().mode() & 0o222,
        0
    );
    assert!(old_raw.join("output.control.md").is_file());
    let manifest = fx.manifest("t1");
    assert_eq!(
        manifest["runs"]["control"]["attempts"][0]["state"],
        "running"
    );
    assert_eq!(manifest["runs"]["control"]["attempts"][1]["state"], "done");
}

#[test]
fn run_refuses_changed_frozen_file() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    write(&fx.rsdd.join("eval/control-brief.md"), "changed\n");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("frozen files changed"), "{err}");
    assert!(!fx.task_dir("t1").join("runs/control").exists());
}

#[test]
fn run_refuses_new_prompt_after_freeze() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    write(&fx.rsdd.join("eval/prompts/extra.md"), "new\n");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("frozen file set changed"), "{err}");
}

#[test]
fn run_refuses_changed_agent_version() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let output = Command::new(BIN)
        .arg("--root")
        .arg(&fx.root)
        .args(["run", "t1", "control", "--out-of-order"])
        .env("XDG_CACHE_HOME", &fx.cache)
        .env("FAKE_CLAUDE_VERSION", "10.0.0 (Claude Code)")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("version changed"));
}

#[test]
fn run_refuses_other_agent_and_unknown_variant() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let err = fx.fails(&["run", "t1", "control", "--agent", "pi", "--out-of-order"]);
    assert!(err.contains("frozen agent CLI is `claude`"), "{err}");
    let err = fx.fails(&["run", "t1", "bogus"]);
    assert!(err.contains("unknown variant"), "{err}");
}

#[test]
fn run_refuses_edited_task_text() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let path = fx.task_dir("t1").join("public/task.md");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&path, "edited\n").unwrap();
    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("public/task.md changed"), "{err}");
}

#[test]
fn run_refuses_dirty_existing_worktree() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    let worktree = fx.worktree("t1", "control");
    fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    let head = git(&fx.repo, &["rev-parse", "HEAD"]);
    git(
        &fx.repo,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().unwrap(),
            &head,
        ],
    );
    write(&worktree.join("stray.txt"), "x\n");
    let err = fx.fails(&["run", "t1", "control", "--out-of-order"]);
    assert!(err.contains("is not clean"), "{err}");
}
