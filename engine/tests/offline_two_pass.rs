mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{BIN, Fixture, json, read, write};

const LIST_PROMPT: &str = "# open decisions\nTask: `{{TASK_FILE}}`\n";
const BRIEF: &str = "# reviewer pass 2\nTask: `{{TASK_FILE}}`\nListed: `{{DECISIONS_FILE}}`\nDiff: `{{DIFF_FILE}}`\nRepository: `{{REPO_DIR}}`\n";
const LIST: &str = "## Decisions to confirm\n\n### 1. LISTED-ONE\n- **Question:** q?\n- **Why:** w\n- **Alternatives:**\n  - **A:** a\n  - **B:** b\n\n### 2. LISTED-TWO\n- **Question:** q?\n- **Why:** w\n- **Alternatives:**\n  - **A:** a\n  - **B:** b\n";
const ACCOUNTING: &str =
    "\n## Accounting\n- [L1, asked 1] one\n- [L2, noticed] two\n- [diff, asked 2] purge\n";

// Entries 1 and 2 are the questions, entry 3 is the noticed line.
const MATCHES: &str = r#"{"matches": [
  {"item": 1, "question": 1, "type": "full", "reading": "strict", "reason": "r"},
  {"item": 2, "question": 3, "type": "partial", "reading": "strict", "reason": "r"},
  {"item": 3, "question": 2, "type": "partial", "reading": "lenient", "reason": "r"}
]}"#;

fn review(accounting: &str) -> String {
    format!(
        "## Decisions to confirm\n\n### 1. Retention period\n- **Now:** forever (`src/app.txt:1`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** forever — k\n  - **A:** 30 days — a\n\n### 2. Who may purge\n- **Now:** anyone (`src/app.txt:1`).\n- **Risk:** r\n- **Question:** q\n- **Options:**\n  - **Keep:** anyone — k\n  - **A:** admins — a\n\n## Noticed, not asked\n- Ring numbers are reused.\n{accounting}"
    )
}

struct Setup {
    f: Fixture,
    inputs: PathBuf,
    reference: PathBuf,
    lists: PathBuf,
    out: PathBuf,
}

impl Setup {
    /// One task with two finished list runs.
    fn new() -> Setup {
        let f = Fixture::new();
        write(&f.rsdd.join("eval/prompts/open-decisions.md"), LIST_PROMPT);
        write(&f.rsdd.join("skills/rsdd/agents/reviewer-pass2.md"), BRIEF);
        let base = f.tmp.path().canonicalize().unwrap();
        let s = Setup {
            inputs: base.join("offline-inputs"),
            reference: base.join("offline-reference"),
            lists: base.join("offline-lists"),
            out: base.join("offline-out"),
            f,
        };
        write(&s.inputs.join("tasks/t01/task.md"), "Add retention.\n");
        write(&s.inputs.join("tasks/t01/rsdd.diff"), "+retention\n");
        write(
            &s.reference.join("t01.md"),
            "1. Retention period\n2. Ring reuse\n3. Who may purge\n4. Export format\n",
        );
        s.f.respond("open-decisions.md", LIST);
        s.f.respond("reviewer.md", &review(ACCOUNTING));
        s.f.respond("match.md", MATCHES);
        let listed = s
            .command("offline-task-only", &s.lists)
            .args(["--runs", "2", "--model", "list-model"])
            .output()
            .unwrap();
        assert!(listed.status.success());
        fs::remove_file(s.f.log.join("calls.jsonl")).unwrap();
        s
    }

    fn command(&self, name: &str, out: &Path) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg(name)
            .arg("--inputs")
            .arg(&self.inputs)
            .arg("--out")
            .arg(out)
            .arg("--rsdd-repo")
            .arg(&self.f.rsdd)
            .arg("--bin")
            .arg(&self.f.fake)
            .env("XDG_CACHE_HOME", &self.f.cache)
            .env("FAKE_CLAUDE_LOG", &self.f.log)
            .env("FAKE_RESPONSES", &self.f.responses)
            .env_remove("RSDD_EVAL_ROOT");
        command
    }

    fn run(&self, runs: &str, extra: &[&str]) -> Output {
        self.command("offline-two-pass", &self.out)
            .arg("--reference")
            .arg(&self.reference)
            .arg("--lists")
            .arg(&self.lists)
            .args(["--model", "test-model", "--effort", "high", "--jobs", "2"])
            .args(["--runs", runs])
            .args(extra)
            .output()
            .unwrap()
    }

    fn ok(&self, runs: &str, extra: &[&str]) {
        let output = self.run(runs, extra);
        assert!(
            output.status.success(),
            "offline-two-pass failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fails(&self, runs: &str) -> String {
        let output = self.run(runs, &[]);
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).to_string()
    }

    fn count(&self, role: &str) -> usize {
        self.f.calls().iter().filter(|c| c["role"] == role).count()
    }

    fn list_file(&self, run: u32) -> PathBuf {
        self.lists
            .join(format!("runs/t01/task-only/{run:02}/decisions.json"))
    }

    fn rename_in_list(&self, run: u32, title: &str) {
        let path = self.list_file(run);
        let text = read(&path).replace("LISTED-ONE", title);
        fs::write(&path, text).unwrap();
    }
}

#[test]
fn each_review_run_gets_its_own_list_and_nothing_else() {
    let s = Setup::new();
    s.rename_in_list(2, "SECOND-LIST");
    s.ok("2", &[]);
    let calls = s.f.calls();
    assert_eq!(s.count("reviewer"), 2);
    assert_eq!(s.count("match"), 2);

    let mut lists = Vec::new();
    for call in calls.iter().filter(|c| c["role"] == "reviewer") {
        let prompt = call["prompt"].as_str().unwrap();
        assert!(prompt.contains("Work from the task, the listed decisions and the diff only"));
        let all = call.to_string();
        for hidden in [&s.inputs, &s.reference, &s.lists, &s.out, &s.f.rsdd] {
            assert!(!all.contains(&hidden.display().to_string()), "{all}");
        }
        let cwd = PathBuf::from(call["cwd"].as_str().unwrap());
        let mut names: Vec<String> = fs::read_dir(&cwd)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["decisions.md", "diff.patch", "home", "task.md"]);
        let settings = read(&cwd.join("home/settings.json"));
        for denied in [&s.inputs, &s.reference, &s.lists, &s.out, &s.f.rsdd] {
            assert!(
                settings.contains(&format!("Read(/{}/**)", denied.display())),
                "{settings}"
            );
        }
        lists.push(read(&cwd.join("decisions.md")));
    }
    lists.sort();
    assert!(lists[0].contains("### 1. LISTED-ONE\n- **Question:** q?"));
    assert!(lists[1].contains("### 1. SECOND-LIST\n"));
    assert!(lists[1].contains("### 2. LISTED-TWO\n"));

    let setup = json(&s.out.join("offline.json"));
    assert!(setup["briefs"]["two-pass"]["sha256"].is_string());
    assert_eq!(setup["lists"]["model"], "list-model");
    let hashes = setup["lists"]["sha256"].as_object().unwrap();
    assert_eq!(hashes.len(), 2);
    assert_ne!(hashes["t01/01"], hashes["t01/02"]);

    let stored = json(&s.out.join("runs/t01/two-pass/01/review.json"));
    assert_eq!(stored["questions"].as_array().unwrap().len(), 2);
    assert_eq!(stored["noticed"].as_array().unwrap().len(), 1);
    assert_eq!(stored["violations"].as_array().unwrap().len(), 0);

    let report = read(&s.out.join("report.md"));
    assert!(report.contains("**Tasks 1–5 are tuning data.**"));
    assert!(report.contains("**There was no repository.**"));
    assert!(
        report.contains("| two-pass | 2.0 | 1.0 | 1.0 / 2.0 | 1.0 | 2.0 / 1.0 | 1.0 / 0.0 | 0.0 |"),
        "{report}"
    );
    assert!(report.contains("| 2. Ring reuse | Q 0/2 · N 2/2 | Q 0/2 · N 2/2 |"));
    assert!(report.contains("| 3. Who may purge | Q 0/2 · N 0/2 | Q 2/2 · N 0/2 |"));

    s.ok("2", &[]);
    s.ok("2", &["--report-only"]);
    assert_eq!(s.f.calls().len(), calls.len());
}

#[test]
fn changed_or_missing_lists_are_refused_and_new_runs_are_added() {
    let s = Setup::new();
    s.ok("1", &[]);
    s.ok("2", &[]);
    assert_eq!(s.count("reviewer"), 2);
    let error = s.fails("3");
    assert!(error.contains("no list for t01 run 3"), "{error}");

    // The list of run 2 is still recorded when only run 1 is asked for.
    s.ok("1", &[]);
    s.rename_in_list(2, "CHANGED");
    let error = s.fails("2");
    assert!(error.contains("the list t01/02 changed"), "{error}");
    s.rename_in_list(1, "CHANGED");
    assert!(s.fails("1").contains("the list t01/01 changed"));

    write(&s.inputs.join("tasks/t01/task.md"), "Another task.\n");
    assert!(s.fails("1").contains("another task text"));
    let text = read(&s.list_file(1)).replace("\"state\": \"done\"", "\"state\": \"failed\"");
    fs::write(s.list_file(1), text).unwrap();
    assert!(s.fails("1").contains("is not finished"));

    let brief = s.f.rsdd.join("skills/rsdd/agents/reviewer-pass2.md");
    write(&brief, &format!("{BRIEF}More.\n"));
    assert!(s.fails("1").contains("the two-pass brief changed"));
    assert_eq!(s.count("reviewer"), 2);
}

#[test]
fn a_review_without_a_full_accounting_is_sent_back_once() {
    let s = Setup::new();
    s.f.respond(
        "reviewer.md",
        &review("\n## Accounting\n- [L1, asked 1] one\n"),
    );
    s.f.respond("resume.md", &review(ACCOUNTING));
    s.ok("1", &[]);
    assert_eq!(s.count("resume"), 1);
    let stored = json(&s.out.join("runs/t01/two-pass/01/review.json"));
    let violations = stored["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1, "{violations:?}");
    let note = violations[0].as_str().unwrap();
    assert!(note.contains("exactly one line for each of the 2 listed decisions"));
    assert!(note.contains("question 2 has no line"));
}
