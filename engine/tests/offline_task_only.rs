mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{BIN, Fixture, json, read, write};

const PROMPT: &str =
    "# Open decisions prompt\n\nFor humans.\n\n---\n\n# open decisions\nTask: `{{TASK_FILE}}`\n";

const MATCHES: &str = r#"{"matches": [
  {"item": 1, "question": 1, "type": "full", "reading": "strict", "reason": "retention"},
  {"item": 2, "question": 6, "type": "full", "reading": "strict", "reason": "ring reuse"},
  {"item": 3, "question": 2, "type": "partial", "reading": "lenient", "reason": "purge"}
]}"#;

fn entries(count: usize) -> String {
    let mut text = String::from("## Decisions to confirm\n");
    for n in 1..=count {
        text.push_str(&format!(
            "\n### {n}. Choice {n}\n- **Question:** Which answer to choice {n}?\n- **Why:** data is lost\n- **Alternatives:**\n  - **A:** this\n  - **B:** that\n"
        ));
    }
    text
}

struct Setup {
    f: Fixture,
    inputs: PathBuf,
    reference: PathBuf,
    out: PathBuf,
}

impl Setup {
    fn new() -> Setup {
        let f = Fixture::new();
        write(&f.rsdd.join("eval/prompts/open-decisions.md"), PROMPT);
        let base = f.tmp.path().canonicalize().unwrap();
        let inputs = base.join("offline-inputs");
        write(&inputs.join("tasks/t01/task.md"), "Add retention.\n");
        write(&inputs.join("tasks/t01/rsdd.diff"), "+SECRET-DIFF\n");
        // A stored diff is not needed at all.
        write(&inputs.join("tasks/t02/task.md"), "Add export.\n");
        let reference = base.join("offline-reference");
        for task in ["t01", "t02"] {
            write(
                &reference.join(format!("{task}.md")),
                "1. Retention period\n2. Ring reuse\n3. Who may purge\n4. Export format\n",
            );
        }
        f.respond("open-decisions.md", &entries(6));
        f.respond("match.md", MATCHES);
        let out = base.join("offline-out");
        Setup {
            f,
            inputs,
            reference,
            out,
        }
    }

    fn run(&self, extra: &[&str]) -> Output {
        let runs = if extra.contains(&"--runs") {
            &[][..]
        } else {
            &["--runs", "2"][..]
        };
        Command::new(BIN)
            .arg("offline-task-only")
            .arg("--inputs")
            .arg(&self.inputs)
            .arg("--reference")
            .arg(&self.reference)
            .arg("--out")
            .arg(&self.out)
            .arg("--rsdd-repo")
            .arg(&self.f.rsdd)
            .arg("--bin")
            .arg(&self.f.fake)
            .args(["--jobs", "2"])
            .args(runs)
            .args(extra)
            .env("XDG_CACHE_HOME", &self.f.cache)
            .env("FAKE_CLAUDE_LOG", &self.f.log)
            .env("FAKE_RESPONSES", &self.f.responses)
            .env_remove("RSDD_EVAL_ROOT")
            .output()
            .unwrap()
    }

    fn ok(&self, extra: &[&str]) {
        let mut args = vec!["--model", "test-model", "--effort", "high"];
        args.extend(extra);
        let output = self.run(&args);
        assert!(
            output.status.success(),
            "offline-task-only failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn fails(&self, extra: &[&str]) -> String {
        let output = self.run(extra);
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).to_string()
    }

    fn count(&self, role: &str) -> usize {
        self.f.calls().iter().filter(|c| c["role"] == role).count()
    }

    fn decisions(&self) -> serde_json::Value {
        json(&self.run_dir().join("decisions.json"))
    }

    fn run_dir(&self) -> PathBuf {
        self.out.join("runs/t01/task-only/01")
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

#[test]
fn the_agent_gets_only_the_task_text_and_the_report_counts_both_readings() {
    let s = Setup::new();
    s.ok(&[]);
    assert_eq!(s.count("open-decisions"), 4);
    assert_eq!(s.count("match"), 4);

    let calls = s.f.calls();
    for call in calls.iter().filter(|c| c["role"] == "open-decisions") {
        let prompt = call["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("# open decisions"), "{prompt}");
        let all = call.to_string();
        for hidden in [&s.inputs, &s.reference, &s.out, &s.f.rsdd] {
            assert!(!all.contains(&hidden.display().to_string()), "{all}");
        }
        for word in ["SECRET-DIFF", "diff", "t01", "t02", "task-only"] {
            assert!(!all.contains(word), "{word} in {all}");
        }
        assert!(all.contains("test-model") && all.contains("high"));
        // The staging directory holds the task text and the agent's home.
        let cwd = PathBuf::from(call["cwd"].as_str().unwrap());
        assert_eq!(names(&cwd), ["home", "task.md"]);
        let settings = read(&cwd.join("home/settings.json"));
        for denied in [&s.inputs, &s.reference, &s.out, &s.f.rsdd] {
            let rule = format!("Read(/{}/**)", denied.canonicalize().unwrap().display());
            assert!(settings.contains(&rule), "{settings}");
        }
    }

    let matching = json(&s.run_dir().join("match.json"));
    assert_eq!(matching["questions"], 6);
    assert_eq!(matching["matches"].as_array().unwrap().len(), 3);
    assert_eq!(matching["matches"][2]["reading"], "lenient");

    let setup = json(&s.out.join("offline.json"));
    assert_eq!(setup["repository_access"], false);
    assert_eq!(setup["effort"], "high");
    assert_eq!(
        setup["briefs"]["task-only"]["sha256"]
            .as_str()
            .unwrap()
            .len(),
        64
    );

    let report = read(&s.out.join("report.md"));
    assert!(report.contains("**Tasks 1–5 are tuning data.**"));
    assert!(report.contains("**The agent saw only the task text.**"));
    assert!(
        report.contains("| 12.0 | 4.0 / 6.0 | 2.0 | 4.0 / 2.0 | 8.0 / 6.0 | 0.0 |"),
        "{report}"
    );
    assert!(report.contains("| 1. Retention period | 2/2 | 2/2 | 2/2 |"));
    assert!(report.contains("| 2. Ring reuse | 2/2 | 2/2 | 0/2 |"));
    assert!(report.contains("| 3. Who may purge | 0/2 | 2/2 | 0/2 |"));
    assert!(report.contains("| 4. Export format | 0/2 | 0/2 | 0/2 |"));
    let summary = json(&s.out.join("summary.json"));
    assert_eq!(summary["diff_access"], false);
    assert_eq!(summary["tasks"][0]["items"][2]["raised_lenient"], 2);

    // Finished runs are kept; an interrupted one is set aside and repeated.
    s.ok(&[]);
    s.ok(&["--report-only"]);
    assert_eq!(s.f.calls().len(), calls.len());
    fs::remove_file(s.run_dir().join("decisions.json")).unwrap();
    s.ok(&[]);
    assert_eq!(s.count("open-decisions"), 5);
    assert_eq!(s.count("match"), 5);
    assert_eq!(names(&s.out.join("runs/t01/task-only")).len(), 3);
}

#[test]
fn a_changed_setup_is_refused() {
    let s = Setup::new();
    s.ok(&[]);
    let calls = s.f.calls().len();
    let error = s.fails(&["--model", "other-model"]);
    assert!(error.contains("model `test-model` recorded"), "{error}");
    let prompt = s.f.rsdd.join("eval/prompts/open-decisions.md");
    write(&prompt, &format!("{PROMPT}More.\n"));
    let error = s.fails(&[]);
    assert!(error.contains("the task-only brief changed"), "{error}");
    write(&prompt, PROMPT);
    let matcher = s.f.rsdd.join("eval/prompts/match.md");
    write(&matcher, &format!("{}More.\n", common::MATCH_PROMPT));
    let error = s.fails(&[]);
    assert!(error.contains("match.md changed"), "{error}");
    write(&matcher, common::MATCH_PROMPT);
    assert_eq!(s.f.calls().len(), calls);

    write(&s.inputs.join("tasks/t01/task.md"), "Another task.\n");
    let output = s.run(&[]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("the task text changed"));
    assert_eq!(s.f.calls().len(), calls);
}

#[test]
fn a_malformed_list_is_sent_back_once() {
    let s = Setup::new();
    let args = ["--runs", "1", "--tasks", "t01"];

    // Unreadable twice: the run fails, is not matched and is not scored as
    // "nothing found".
    s.f.respond("open-decisions.md", "Some prose.\n");
    s.f.respond("open-decisions-resume.md", "More prose.\n");
    s.ok(&args);
    assert_eq!(s.count("open-decisions-resume"), 1);
    assert_eq!(s.count("match"), 0);
    assert_eq!(s.decisions()["state"], "failed");
    assert!(read(&s.out.join("report.md")).contains("**Incomplete:** 1 runs"));

    // The next invocation repeats it; past the limit the first ten are used.
    s.f.respond("open-decisions-resume.md", &entries(12));
    s.ok(&args);
    assert_eq!(s.count("open-decisions-resume"), 2);
    let decisions = s.decisions();
    assert_eq!(decisions["state"], "done");
    assert_eq!(decisions["entries"].as_array().unwrap().len(), 10);
    assert_eq!(decisions["violations"].as_array().unwrap().len(), 3);
    assert!(read(&s.out.join("report.md")).contains("output sent back once"));
}
