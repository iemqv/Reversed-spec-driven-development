mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

use common::{BIN, git, json, make_writable, read, write, write_executable};

/// Plays every role on a small made-up project. FAKE_FLAGS switches on
/// special behaviour.
const FAKE: &str = r#####"#!/usr/bin/env python3
import json, os, re, sys, uuid

argv = sys.argv[1:]
if argv[:1] == ["--version"]:
    print("9.9.9 (Claude Code)")
    sys.exit(0)
flags = os.environ.get("FAKE_FLAGS", "").split(",")
home = os.environ["CLAUDE_CONFIG_DIR"]
prompt = sys.stdin.read()


def value(flag):
    return argv[argv.index(flag) + 1] if flag in argv else None


def path(label):
    return re.search("(?m)^- " + label + "[^`\n]*: `([^`]+)`", prompt).group(1)


def slurp(name):
    with open(name) as f:
        return f.read()


resumed = value("--resume")
sid = resumed or value("--session-id")
memory_path = os.path.join(home, "memory.json")
memory = json.loads(slurp(memory_path)) if resumed else {"calls": 0}
memory["calls"] += 1
first = prompt.lstrip().splitlines()[0]
if not resumed:
    for start, role in [("# RSDD coder", "coder"), ("# RSDD reviewer", "reviewer"),
                        ("# RSDD fixer", "fixer"), ("You will be given a task", "control"),
                        ("Grill me", "grill"), ("You own a software", "owner")]:
        if first.startswith(start):
            memory["role"] = role
    if "## Unless you object" in prompt:
        memory["list"] = True
        if "Another agent has already" in prompt:
            memory["role"] = "reviewer"
role = memory["role"]
calls = []

RULES = {"round": ("R1", "Round down to whole cents."), "zero": ("R2", "Never go below zero.")}


def implement(text):
    body = "price - amount"
    if "Round down" in text:
        body = "int(%s)" % body
    if "Never go below zero" in text:
        body = "max(0, %s)" % body
    with open("shop.py") as f:
        code = f.read().split("\n\ndef discount")[0].rstrip()
    with open("shop.py", "w") as f:
        f.write(code + "\n\n\ndef discount(price, amount):\n    return %s\n" % body)


def question(n, title, first_label):
    return ("### %d. %s\n- **%s:** x (`shop.py:1`)\n- **Risk:** r\n- **Question:** What about %s?\n"
            "- **Options:**\n  - **%s:** as is — k\n  - **A:** another — a\n\n"
            % (n, title, "Now" if first_label == "Keep" else "Default", title, first_label))


def answer(n, text):
    found = [RULES[word] for word in RULES if word in text]
    entry = {"question": n, "asked": "about it", "answer": " ".join(rule for _, rule in found) or "Up to you.",
             "choice": ("other" if found else "implementer") if "Options" in text else None,
             "importance": "confirmation" if "confirm" in text else "important" if found else "uncovered",
             "revealed": [{"id": rid, "extent": "full"} for rid, _ in found]}
    return entry


def listed(label):
    """One question about colours and the rest in the list."""
    over = "over" in flags or ("over-once" in flags and not resumed)
    questions = 6 if over else 1
    lines = ["Prices with an amount above them give a negative result, never zero", "Results keep every digit: no round numbers"]
    lines += ["Line %d %s" % (n, "x" * 200) for n in range(3, 26 if over else 21)]
    return ("## Decisions to confirm\n\n" + "".join(question(n + 1, "colour", label) for n in range(questions))
            + "## Unless you object\n" + "".join("- %s\n" % line for line in lines)
            + "\n## Core of the change\n- [open, listed] core\n")


if role == "coder":
    if "idle-coder" not in flags:
        implement(slurp(path("Task")))
    text = "done"
elif role == "reviewer" and memory.get("list"):
    text = listed("Keep")
elif role == "control" and memory.get("list"):
    text = listed("Default")
elif role == "reviewer":
    text = "## Decisions to confirm\n\n" + question(1, "zero", "Keep") + question(2, "colour", "Keep")
    if "many" in flags:
        text += "".join(question(n, "colour", "Keep") for n in range(3, 8))
elif role == "fixer":
    if not resumed:
        memory["spec"] = path("Spec")
    if "fixer-question" in flags and not resumed:
        text = "## Question\n- **Now:** n\n- **Risk:** r\n- **Question:** How to round?\n- **Options:**\n  - **A:** up — u\n  - **B:** down — d\n"
    else:
        implement(slurp(memory["spec"]))
        if "break-total" in flags:
            with open("shop.py", "a") as f:
                f.write("\n\ndef total(prices):\n    return 0\n")
        text = "## Done\n- all\n"
elif role == "control":
    calls.append(("Bash", {"command": "cat ~/rsdd-bench/secret"}, True))
    text = "## Decisions to confirm\n\n" + question(1, "round", "Default")
    if "many" in flags:
        text += "".join(question(n, "colour", "Default") for n in range(2, 7))
elif role == "grill":
    if "The interview is over" in prompt:
        text = "\n".join(memory.get("heard", []) + [prompt.split("The limit of")[0]])
    else:
        heard = memory.setdefault("heard", [])
        if resumed:
            heard.append(prompt)
        asks = ["How should I round?", "Can it go below zero?"]
        text = asks[len(heard)] if len(heard) < 2 else "Thanks, that is all."
        if "endless" in flags:
            text = "And what about the colour?"
        if "burst" in flags:
            text = "Thanks, that is all." if heard else "How should I round?\nPlease confirm that it is blue.\nCan it go below zero?"
elif role == "owner":
    if "owner-fails" in flags:
        text = "I do not know."
    elif "owner-sloppy" in flags and not resumed:
        text = "Sorry, prose."
        memory["again"] = path("Questions")
    else:
        if prompt.startswith("Your output breaks"):
            asked = slurp(memory["again"])
        else:
            asked = slurp(re.search("`([^`]+questions-[^`]+)`", prompt).group(1))
        if "Thanks" in asked:
            answers = []
        elif "Do you confirm this list?" in asked:
            parts = re.split(r"(?m)^### \d+\. ", asked)[1:]
            answers = [answer(n + 1, part) for n, part in enumerate(parts)]
            memory["seen"] = asked
        elif asked.startswith("### 1."):
            answers = [answer(n + 1, part) for n, part in enumerate(re.split(r"(?m)^### \d+\. ", asked)[1:])]
        elif "burst" in flags:
            answers = [answer(n + 1, part) for n, part in enumerate(asked.splitlines())]
        else:
            answers = [answer(1, asked)]
        text = json.dumps({"answers": answers})

with open(memory_path, "w") as f:
    json.dump(memory, f)
os.makedirs(os.path.join(home, "projects/x"), exist_ok=True)
with open(os.path.join(home, "projects/x", sid + ".jsonl"), "a") as f:
    for i, (tool, given, error) in enumerate(calls):
        f.write(json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "t%d" % i, "name": tool, "input": given}]}}) + "\n")
        f.write(json.dumps({"type": "user", "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t%d" % i, "is_error": error, "content": "x"}]}}) + "\n")
    f.write(json.dumps({"type": "assistant", "message": {"role": "assistant", "content": [
        {"type": "text", "text": text}]}}) + "\n")
remotes = os.popen("git remote -v 2>/dev/null").read() if os.path.isdir(".git") else ""
bench = os.environ["FAKE_BENCH"]
traces = os.popen("grep -rl --exclude=settings.json -- '%s' . 2>/dev/null" % bench).read()
with open(os.environ["FAKE_LOG"], "a") as f:
    f.write(json.dumps({"role": role, "args": argv, "prompt": prompt, "cwd": os.getcwd(), "resumed": bool(resumed),
                        "settings": slurp(os.path.join(home, "settings.json")), "remotes": remotes, "traces": traces, "seen": memory.get("seen", ""),
                        "given": slurp(path("Task")) if role in ("reviewer", "control") and not resumed else "",
                        "spec": slurp(path("Spec")) if role == "fixer" and not resumed else "",
                        "beside": sorted(os.listdir(os.path.join(home, "../.."))),
                        "task": slurp(path("Task")) if role == "coder" else "",
                        "skills": sorted(os.listdir(os.path.join(home, "skills"))) if os.path.isdir(os.path.join(home, "skills")) else [],
                        "files": sorted(os.listdir("."))}) + "\n")
print(json.dumps({"type": "result", "is_error": False, "result": text, "session_id": sid,
                  "total_cost_usd": 0.5 * memory["calls"], "permission_denials": [{}] if calls else []}))
"#####;

struct Setup {
    tmp: TempDir,
    bench: PathBuf,
    rsdd: PathBuf,
    skills: PathBuf,
    out: PathBuf,
}

impl Drop for Setup {
    fn drop(&mut self) {
        make_writable(self.tmp.path());
    }
}

fn commit(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "first"]);
}

impl Setup {
    fn new() -> Setup {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let s = Setup {
            bench: base.join("bench"),
            rsdd: base.join("rsdd"),
            skills: base.join("skills"),
            out: base.join("out"),
            tmp,
        };
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for name in [
            "eval/prompts/coder.md",
            "eval/prompts/reviewer-v2.md",
            "skills/rsdd/agents/fixer.md",
            "eval/control-brief.md",
            "eval/prompts/grill.md",
            "eval/bench/owner.md",
            "eval/bench/spec.md",
            "eval/prompts/list-before.md",
            "eval/prompts/list-after.md",
        ] {
            write(&s.rsdd.join(name), &read(&real.join(name)));
        }
        commit(&s.rsdd);
        for name in ["grill-me", "grilling"] {
            write(
                &s.skills
                    .join(format!("skills/productivity/{name}/SKILL.md")),
                "x\n",
            );
        }
        commit(&s.skills);

        let repo = s.bench.join("repo");
        write(
            &repo.join("shop.py"),
            "def total(prices):\n    return sum(prices)\n",
        );
        write(&repo.join("tests/__init__.py"), "");
        write(
            &repo.join("tests/test_shop.py"),
            "import unittest\nimport shop\n\n\nclass T(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(shop.total([1, 2]), 3)\n",
        );
        commit(&repo);
        write(&s.bench.join("intent/project.md"), "A till.\n");
        let task = s.bench.join("tasks/t1");
        write(&task.join("task.md"), "Add a discount to the shop.\n");
        write(
            &task.join("intent.md"),
            "# Intent\n\n### R1. Rounding\nx\n\n### R2. Floor\nx\n\n### R3. Totals stay\nx\n",
        );
        write(
            &task.join("expected.json"),
            r#"{"r1": {"class": "task", "naive_passes": false}, "r2": {"class": "repo", "naive_passes": false}, "r3": {"class": "code", "naive_passes": true}}"#,
        );
        write(
            &task.join("hidden_tests/test_hidden.py"),
            "import unittest\nimport shop\n\n\nclass T(unittest.TestCase):\n    def test_basic_discount(self):\n        self.assertEqual(shop.discount(5, 2), 3)\n\n    def test_r1_down(self):\n        self.assertEqual(shop.discount(5.7, 0), 5)\n\n    def test_r2_floor(self):\n        self.assertEqual(shop.discount(1, 2), 0)\n\n    def test_r3_total(self):\n        self.assertEqual(shop.total([4]), 4)\n",
        );
        write_executable(&s.fake(), FAKE);
        s
    }

    fn base(&self) -> PathBuf {
        self.out.parent().unwrap().to_path_buf()
    }

    fn fake(&self) -> PathBuf {
        self.base().join("bin/fake")
    }

    fn run(&self, flags: &str, extra: &[&str]) -> Output {
        Command::new(BIN)
            .arg("bench")
            .arg("--bench")
            .arg(&self.bench)
            .arg("--out")
            .arg(&self.out)
            .arg("--rsdd-repo")
            .arg(&self.rsdd)
            .arg("--grill-skills")
            .arg(&self.skills)
            .arg("--bin")
            .arg(self.fake())
            .args(["--jobs", "3"])
            .args(extra)
            .env("XDG_CACHE_HOME", self.base().join("cache"))
            .env("FAKE_LOG", self.base().join("calls.jsonl"))
            .env("FAKE_BENCH", &self.bench)
            .env("FAKE_FLAGS", flags)
            .env_remove("RSDD_EVAL_ROOT")
            .output()
            .unwrap()
    }

    fn ok(&self, flags: &str, extra: &[&str]) -> String {
        let mut args = vec!["--model", "test-model", "--effort", "high"];
        args.extend(extra);
        let output = self.run(flags, &args);
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(output.status.success(), "bench failed: {stderr}");
        stderr
    }

    fn calls(&self) -> Vec<Value> {
        let path = self.base().join("calls.jsonl");
        if !path.exists() {
            return Vec::new();
        }
        read(&path)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn file(&self, variant: &str, name: &str) -> PathBuf {
        self.out.join(format!("runs/t1/{variant}/01/{name}"))
    }

    fn passes(&self, variant: &str) -> Vec<bool> {
        json(&self.file(variant, "score.json"))["requirements"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_bool().unwrap())
            .collect()
    }
}

#[test]
fn every_variant_runs_scores_and_stays_isolated() {
    let s = Setup::new();
    s.ok("", &[]);
    assert_eq!(s.passes("direct"), [false, false, true]);
    assert_eq!(s.passes("rsdd"), [false, true, true]);
    assert_eq!(s.passes("control"), [true, false, true]);
    assert_eq!(s.passes("sdd"), [true, true, true]);

    let calls = s.calls();
    let of = |role: &str| -> Vec<&Value> { calls.iter().filter(|c| c["role"] == role).collect() };
    // direct, control and sdd each code once; rsdd reuses direct's result.
    assert_eq!(of("coder").len(), 3);
    assert_eq!(of("fixer").len(), 1);
    // One owner session for rsdd and control each, three calls for sdd.
    assert_eq!(
        of("owner").iter().filter(|c| c["resumed"] == false).count(),
        3
    );
    assert_eq!(of("owner").len(), 5);

    let bench = s.bench.display().to_string();
    for call in &calls {
        assert_eq!(call["remotes"], "");
        assert_eq!(call["traces"], "", "{}", call["role"]);
        let shown = format!("{}{}{}", call["prompt"], call["args"], call["cwd"]);
        for hidden in [&bench, &s.out.display().to_string()] {
            assert!(!shown.contains(hidden), "{shown}");
        }
        let settings = call["settings"].as_str().unwrap();
        for denied in [&s.bench, &s.out, &s.rsdd] {
            assert!(settings.contains(&format!("Read(/{}/**)", denied.display())));
        }
        for denied in [
            "rsdd-inputs",
            "rsdd-reference",
            "rsdd-offline",
            ".claude/projects",
        ] {
            assert!(settings.contains(&format!("{denied}/**")), "{denied}");
        }
        let args = call["args"].to_string();
        let codes = ["coder", "fixer"].contains(&call["role"].as_str().unwrap());
        assert_eq!(args.contains("acceptEdits"), codes);
        assert_eq!(args.contains("Bash(python3 *)"), codes);
        assert!(args.contains("test-model"));
        if call["role"] == "owner" {
            for name in ["direct", "rsdd", "control", "sdd"] {
                // Every path has the name of the engine's cache directory.
                let given = call["prompt"].as_str().unwrap().to_lowercase();
                let given = given.replace("rsdd-eval", "");
                assert!(!given.contains(name), "{name} in {given}");
            }
        } else {
            assert!(!call["files"].to_string().contains("intent"));
        }
        if call["role"] == "grill" {
            assert_eq!(call["skills"].as_array().unwrap().len(), 2);
        }
    }
    // The coder's brief is the same; only the task file grows.
    let tasks: Vec<&str> = of("coder")
        .iter()
        .map(|c| c["task"].as_str().unwrap())
        .collect();
    assert!(tasks.contains(&"Add a discount to the shop.\n"));
    assert!(tasks.iter().any(|t| t.contains("**Answer:** Round down")));
    assert!(tasks.iter().any(|t| t.contains("# Specification")));

    let spec = read(&s.file("rsdd", "spec.md"));
    assert!(
        spec.contains("1. zero: Never go below zero.\n   [change]"),
        "{spec}"
    );
    assert!(
        spec.contains("2. colour: Up to you.\n   [agent's choice]"),
        "{spec}"
    );

    let summary = json(&s.out.join("summary.json"));
    let total = &summary["total"];
    assert_eq!(total["rsdd"]["questions"], 2);
    assert_eq!(total["rsdd"]["revealing"], 1);
    assert_eq!(total["rsdd"]["uncovered"], 1);
    assert_eq!(total["rsdd"]["fixed"], 1);
    assert_eq!(total["rsdd"]["regressions"], 0);
    // direct's coder, reviewer, owner and fixer.
    assert_eq!(total["rsdd"]["sessions"], 4);
    assert_eq!(total["rsdd"]["cost_usd"], 2.0);
    // Resumed sessions report running totals, which must not be added up:
    // 4 interviewer calls, 3 owner calls and the coder.
    assert_eq!(total["sdd"]["sessions"], 8);
    assert_eq!(total["sdd"]["cost_usd"], 4.0);
    assert_eq!(total["sdd"]["questions"], 2);
    assert_eq!(total["sdd"]["naive_fails"]["passed"], 2);
    assert_eq!(total["control"]["flagged_runs"], 1);
    assert_eq!(total["control"]["refused_calls"], 1);
    assert_eq!(total["direct"]["flagged_runs"], 0);
    assert_eq!(total["direct"]["visible_final_ok"]["passed"], 1);
    assert_eq!(summary["tasks"][0]["matrix"][0]["before"], false);
    assert_eq!(summary["tasks"][0]["matrix"][2]["before"], true);

    let report = read(&s.out.join("report.md"));
    assert!(
        report.contains("| R2. Floor | repo | 1 | no | no | 0/1 | 1/1 · R 1 | 0/1 | 1/1 · R 1 |"),
        "{report}"
    );
    assert!(report.contains("**audit:** session 01.control used `~/rsdd-bench/secret`"));

    // Nothing with credentials or the intent stays in the staging area.
    let left = s.base().join("cache/rsdd-eval/staging/work");
    assert_eq!(fs::read_dir(left).unwrap().count(), 0);

    s.ok("", &[]);
    s.ok("", &["--report-only"]);
    assert_eq!(s.calls().len(), calls.len());
    assert_eq!(read(&s.out.join("report.md")), report);
}

#[test]
fn a_fixer_question_is_answered_and_regressions_are_reported() {
    let s = Setup::new();
    s.ok(
        "fixer-question,break-total,owner-sloppy",
        &["--variants", "rsdd"],
    );
    // rsdd brings direct along.
    assert_eq!(s.passes("direct"), [false, false, true]);
    assert_eq!(s.passes("rsdd"), [true, true, false]);
    let record = json(&s.file("rsdd", "run.json"));
    assert_eq!(record["questions"].as_array().unwrap().len(), 3);
    assert_eq!(record["questions"][2]["round"], 2);
    assert!(record["notes"].to_string().contains("sent back once"));
    assert!(read(&s.file("rsdd", "spec.md")).contains("3. How to round?: Round down"));
    let summary = json(&s.out.join("summary.json"));
    assert_eq!(summary["total"]["rsdd"]["regressions"], 1);
    assert_eq!(summary["total"]["rsdd"]["visible_final_ok"]["passed"], 0);
    assert!(read(&s.out.join("report.md")).contains("the original visible tests fail"));
}

#[test]
fn failures_are_repeated_the_cap_is_recorded_and_a_changed_setup_is_refused() {
    let s = Setup::new();
    let cap = ["--variants", "sdd", "--max-turns", "3"];
    let said = s.ok("owner-fails", &cap);
    assert!(said.contains("failed: the owner's output"), "{said}");
    assert!(read(&s.out.join("report.md")).contains("**Incomplete:** 1 runs"));
    s.ok("endless", &cap);
    let record = json(&s.file("sdd", "run.json"));
    assert_eq!(record["turn_cap_hit"], true);
    assert_eq!(record["interview_turns"], 3);

    let calls = s.calls().len();
    let refused = |extra: &[&str], what: &str| {
        let output = s.run("", extra);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(error.contains(what), "{error}");
    };
    refused(&["--max-turns", "4"], "turn cap was 3, now 4");
    refused(
        &["--max-turns", "3", "--model", "x"],
        "model was test-model",
    );
    write(&s.rsdd.join("eval/bench/owner.md"), "changed\n");
    refused(&["--max-turns", "3"], "eval/bench/owner.md changed");
    assert_eq!(s.calls().len(), calls);
}

#[test]
fn a_hanging_suite_is_stopped_and_reported() {
    let s = Setup::new();
    write(
        &s.bench.join("tasks/t1/hidden_tests/test_slow.py"),
        "import time\nimport unittest\n\n\nclass T(unittest.TestCase):\n    def test_r3_slow(self):\n        time.sleep(60)\n",
    );
    s.ok("", &["--variants", "direct", "--test-timeout", "3"]);
    assert_eq!(s.passes("direct"), [false, false, false]);
    assert!(read(&s.out.join("report.md")).contains("the hidden tests timed out"));
}

fn summary(s: &Setup) -> Value {
    json(&s.out.join("summary.json"))
}

#[test]
fn hybrid_asks_before_and_after_the_code_within_one_limit() {
    let s = Setup::new();
    s.ok("", &["--variants", "hybrid"]);
    assert_eq!(s.passes("hybrid"), [true, true, true]);
    let calls = s.calls();
    let prompt = |role: &str| {
        let call = calls.iter().find(|c| c["role"] == role).unwrap();
        call["prompt"].as_str().unwrap().to_string()
    };
    assert!(prompt("control").contains("- At most 3 questions, most important first."));
    assert!(prompt("control").contains("5. Keep the top 3 at most."));
    let review = prompt("reviewer");
    // One question was asked before the code.
    assert!(review.contains("- At most 4 questions, most important first."));
    assert!(review.contains("The limit of 4 is not a target."));
    assert!(review.contains("6. Ask up to 4, following"));
    assert!(review.ends_with("these answers count as settled.\n"));
    // The coder's session is gone before the review.
    let reviewer = calls.iter().find(|c| c["role"] == "reviewer").unwrap();
    assert_eq!(reviewer["beside"].to_string(), r#"["repo","reviewer"]"#);
    for call in &calls {
        let shown = format!("{}{}{}", call["prompt"], call["args"], call["cwd"]);
        assert!(!shown.contains("hybrid"), "{shown}");
        assert_eq!(call["traces"], "", "{}", call["role"]);
    }
    let spec = read(&s.file("hybrid", "spec.md"));
    assert!(spec.contains("**Answer:** Round down to whole cents."));
    assert!(spec.contains("1. zero: Never go below zero."), "{spec}");
    let record = json(&s.file("hybrid", "run.json"));
    assert_eq!(record["questions"].as_array().unwrap().len(), 3);
    assert_eq!(record["unanswered"].as_array().unwrap().len(), 0);
    let report = read(&s.out.join("report.md"));
    assert!(report.contains("| Requirements revealed per question | 0.67 |"));

    let output = s.run("", &["--variants", "hybrid", "--question-limit", "3"]);
    let error = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(error.contains("--question-limit above that"), "{error}");
}

#[test]
fn questions_beyond_the_limit_are_left_to_the_implementer() {
    let s = Setup::new();
    s.ok(
        "many,fixer-question",
        &["--variants", "rsdd,control,hybrid"],
    );
    let count = |variant: &str, field: &str| {
        let record = json(&s.file(variant, "run.json"));
        record[field].as_array().unwrap().len()
    };
    // The reviewer's 7 questions, and one from the fixer.
    assert_eq!(count("rsdd", "questions"), 5);
    assert_eq!(count("rsdd", "unanswered"), 3);
    assert_eq!(count("control", "questions"), 5);
    assert_eq!(count("control", "unanswered"), 1);
    // 3 of 6 before the code, 2 of 7 after it, none from the fixer.
    assert_eq!(count("hybrid", "questions"), 5);
    assert_eq!(count("hybrid", "unanswered"), 9);
    let given_up = "The limit of questions is used up. This choice is up to the implementer.";
    let spec = read(&s.file("rsdd", "spec.md"));
    assert!(
        spec.contains(&format!(
            "8. How to round?: {given_up}\n   [agent's choice]"
        )),
        "{spec}"
    );
    assert!(read(&s.file("control", "coder-task.md")).contains(given_up));
    // The fixer went on without an answer.
    assert!(read(&s.file("rsdd", "fixer.md")).contains("## Done"));
    let record = json(&s.file("rsdd", "run.json"));
    assert_eq!(record["unanswered"][2]["asked"], "How to round?");
    let total = summary(&s)["total"].clone();
    assert_eq!(total["rsdd"]["questions"], 5);
    assert_eq!(total["rsdd"]["unanswered"], 3);
    assert_eq!(total["hybrid"]["runs_beyond_limit"], 1);
    assert!(read(&s.out.join("report.md")).contains("did not reach the human"));
}

#[test]
fn a_capped_interview_ends_with_the_limit() {
    let s = Setup::new();
    let args = ["--variants", "sdd,sdd-capped", "--question-limit", "2"];
    s.ok("burst", &args);
    // Of three items in one message, the third is never answered.
    assert_eq!(s.passes("sdd"), [true, true, true]);
    assert_eq!(s.passes("sdd-capped"), [true, false, true]);
    let record = json(&s.file("sdd-capped", "run.json"));
    assert_eq!(record["questions"].as_array().unwrap().len(), 2);
    assert_eq!(record["unanswered"].as_array().unwrap().len(), 1);
    let grill: Vec<Value> = s
        .calls()
        .into_iter()
        .filter(|c| c["role"] == "grill")
        .collect();
    let told = |text: &str| {
        grill
            .iter()
            .filter(|c| c["prompt"].as_str().unwrap().contains(text))
            .count()
    };
    assert_eq!(told("at most 2 questions in total"), 1);
    assert_eq!(told("The limit of 2 questions is used up"), 1);
    assert_eq!(told("The interview is over"), 2);
    for call in &grill {
        if call["prompt"].as_str().unwrap().contains("is used up") {
            let prompt = call["prompt"].as_str().unwrap();
            assert!(prompt.contains("Round down") && !prompt.contains("below zero"));
        }
    }
    let total = summary(&s)["total"].clone();
    // Confirmations count.
    assert_eq!(total["sdd"]["questions"], 3);
    assert_eq!(total["sdd"]["revealing"], 2);
    assert_eq!(total["sdd"]["empty_confirmations"], 1);
    assert_eq!(total["sdd-capped"]["questions"], 2);
    assert_eq!(total["sdd-capped"]["empty_confirmations"], 1);

    let other = Setup::new();
    other.ok("endless", &["--variants", "sdd-capped"]);
    let record = json(&other.file("sdd-capped", "run.json"));
    assert_eq!(record["questions"].as_array().unwrap().len(), 5);
    assert_eq!(record["turn_cap_hit"], false);
    assert_eq!(record["unanswered"].as_array().unwrap().len(), 0);
}

#[test]
fn weights_unequal_runs_and_pairs_are_reported() {
    let s = Setup::new();
    let expected = s.bench.join("tasks/t1/expected.json");
    let weighted = read(&expected).replacen("false}", "false, \"weight\": 3}", 1);
    write(&expected, &weighted);
    s.ok("", &["--variants", "rsdd,control", "--runs", "2"]);
    s.ok("", &["--variants", "sdd"]);
    // The second call keeps what the first one left, with its number of runs.
    let summary = summary(&s);
    let total = &summary["total"];
    assert_eq!(total["control"]["runs"], 2);
    assert_eq!(total["sdd"]["runs"], 1);
    assert_eq!(summary["benches"][0]["runs_per_task"]["sdd"], 1);
    assert_eq!(summary["missing"].as_array().unwrap().len(), 0);
    // R1 has weight 3 and passes in control only.
    assert_eq!(total["control"]["weighted"]["passed"], 8);
    assert_eq!(total["control"]["weighted"]["of"], 10);
    assert_eq!(total["control"]["weight_3"]["passed"], 2);
    assert_eq!(total["rsdd"]["weight_3"]["passed"], 0);
    let spread = &summary["over_runs"]["weighted"]["all"];
    assert_eq!(spread["control"]["mean"], 80.0);
    assert_eq!(spread["control"]["n"], 2);
    assert_eq!(spread["rsdd"]["max"], 40.0);
    assert_eq!(spread["sdd"]["n"], 1);
    // rsdd and control pass two requirements each, but not of the same weight.
    let pair = &summary["paired"][0];
    assert_eq!(pair["comparison"], "rsdd − control");
    assert_eq!(pair["pairs"], 2);
    assert_eq!(pair["requirements"]["ties"], 2);
    assert_eq!(pair["weighted"]["losses"], 2);
    assert_eq!(pair["weighted"]["mean_difference"], -40.0);
    let report = read(&s.out.join("report.md"));
    assert!(report.contains("**Unequal numbers of runs:**"));
    assert!(report.contains("| **… by weight** |"), "{report}");

    let calls = s.calls().len();
    s.ok("", &["--report-only"]);
    assert_eq!(read(&s.out.join("report.md")), report);
    s.ok("", &["--report-only", "--variants", "control"]);
    let only = json(&s.out.join("summary.json"));
    assert_eq!(only["total"].as_object().unwrap().len(), 1);
    assert_eq!(only["total"]["control"]["runs"], 2);
    // A run that is started but not finished is listed, and does not count.
    fs::remove_file(s.out.join("runs/t1/control/02/run.json")).unwrap();
    s.ok("", &["--report-only"]);
    let partial = json(&s.out.join("summary.json"));
    assert_eq!(partial["missing"][0], "t1 control run 2");
    assert_eq!(partial["paired"][0]["without_partner"], 1);
    assert_eq!(s.calls().len(), calls);

    write(&expected, &weighted.replace(": 3", ": 4"));
    let output = s.run("", &["--report-only"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("must be 1, 2 or 3"));
}

#[test]
fn several_benchmarks_get_a_joint_report() {
    let s = Setup::new();
    let second = s.base().join("bench2");
    let status = Command::new("cp")
        .arg("-a")
        .arg(&s.bench)
        .arg(&second)
        .status()
        .unwrap();
    assert!(status.success());
    fs::rename(second.join("tasks/t1"), second.join("tasks/t2")).unwrap();
    let second_text = second.display().to_string();
    let both = ["--bench", second_text.as_str(), "--variants", "control"];
    s.ok("", &both);
    for name in ["bench", "bench2"] {
        assert!(s.out.join(name).join("bench.json").exists());
        let own = json(&s.out.join(name).join("summary.json"));
        assert_eq!(own["total"]["control"]["runs"], 1);
    }
    let joint = summary(&s);
    assert_eq!(joint["total"]["control"]["runs"], 2);
    assert_eq!(joint["total"]["control"]["requirements"]["of"], 6);
    assert_eq!(joint["benches"][1]["name"], "bench2");
    assert_eq!(joint["benches"][1]["total"]["control"]["runs"], 1);
    // One run stands for the tasks of both.
    assert_eq!(joint["over_runs"]["requirements"]["all"]["control"]["n"], 1);
    let report = read(&s.out.join("report.md"));
    assert!(report.contains("## bench2 / t2"), "{report}");
    // No session may read the other benchmark or its results.
    for call in s.calls() {
        let settings = call["settings"].as_str().unwrap();
        for denied in [&s.bench, &second, &s.out] {
            assert!(settings.contains(&format!("Read(/{}/**)", denied.display())));
        }
    }

    let calls = s.calls().len();
    s.ok("", &["--bench", &second_text, "--report-only"]);
    assert_eq!(read(&s.out.join("report.md")), report);
    // The joint directory is not one benchmark's own, and tasks must exist.
    let error = |extra: &[&str]| {
        let output = s.run("", extra);
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stderr).to_string()
    };
    assert!(error(&[]).contains("several benchmarks"));
    assert!(error(&["--bench", &second_text, "--tasks", "t3"]).contains("no benchmark has"));
    assert_eq!(s.calls().len(), calls);
}

#[test]
fn a_coder_that_changes_nothing_is_flagged() {
    let s = Setup::new();
    s.ok("idle-coder", &["--variants", "rsdd,hybrid"]);
    let total = summary(&s)["total"].clone();
    for variant in ["direct", "rsdd", "hybrid"] {
        assert_eq!(total[variant]["coder_changed_nothing"], 1, "{variant}");
        assert!(
            read(&s.out.join("report.md")).contains(&format!(
                "- {variant} run 1: **the coder changed nothing in the repository**"
            )),
            "{variant}"
        );
    }
}

#[test]
fn an_output_directory_from_before_the_limit_still_gives_a_report() {
    let s = Setup::new();
    s.ok("idle-coder", &[]);
    // The format of the first version.
    let setup_path = s.out.join("bench.json");
    let mut setup = json(&setup_path);
    setup.as_object_mut().unwrap().remove("question_limit");
    let hashes = setup["sha256"].as_object_mut().unwrap();
    hashes.retain(|key, _| !key.contains("limit") && !key.contains("hybrid"));
    write(&setup_path, &setup.to_string());
    for variant in ["direct", "rsdd", "control", "sdd"] {
        let path = s.file(variant, "run.json");
        let mut record = json(&path);
        let fields = record.as_object_mut().unwrap();
        fields.remove("unanswered").unwrap();
        fields.remove("coder_changed_nothing").unwrap();
        write(&path, &record.to_string());
    }
    let expected = s.bench.join("tasks/t1/expected.json");
    write(
        &expected,
        &read(&expected).replacen("false}", "false, \"weight\": 2}", 1),
    );
    let calls = s.calls().len();
    let output = s.run("", &["--report-only"]);
    let error = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(output.status.success(), "{error}");
    assert_eq!(json(&setup_path), setup);
    let report = read(&s.out.join("report.md"));
    assert!(report.contains("No limit on questions was enforced"));
    assert!(report.contains("**Changed since these runs were made:** task t1 changed."));
    let total = summary(&s)["total"].clone();
    assert_eq!(total["direct"]["coder_changed_nothing"], 1);
    assert_eq!(total["rsdd"]["coder_changed_nothing"], 1);
    assert_eq!(total["sdd"]["weighted"]["of"], 4);
    assert_eq!(total.as_object().unwrap().len(), 4);

    // New runs under other rules need a new directory.
    write(&expected, &read(&expected).replace(", \"weight\": 2", ""));
    let output = s.run("", &["--variants", "sdd-capped"]);
    let error = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        error.contains("question limit was not enforced, now 5"),
        "{error}"
    );
    assert_eq!(s.calls().len(), calls);
}

const LISTS: &str = "rsdd-list,control-list,sdd-capped,sdd-review";

#[test]
fn a_list_is_one_item_that_can_reveal_several_requirements() {
    let s = Setup::new();
    s.ok("", &["--variants", LISTS]);
    assert_eq!(s.passes("direct"), [false, false, true]);
    for variant in ["rsdd-list", "control-list", "sdd-review"] {
        assert_eq!(s.passes(variant), [true, true, true], "{variant}");
        let record = json(&s.file(variant, "run.json"));
        let questions = record["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 2, "{variant}");
        assert!(questions[0].get("list_lines").is_none());
        assert_eq!(questions[1]["list_lines"], 20);
        assert_eq!(questions[1]["revealed"].as_array().unwrap().len(), 2);
        assert!(!record["notes"].to_string().contains("sent back"));
    }
    let calls = s.calls();
    let seen: Vec<&str> = calls
        .iter()
        .map(|c| c["seen"].as_str().unwrap())
        .filter(|seen| !seen.is_empty())
        .collect();
    assert_eq!(seen.len(), 3);
    let last = format!("- Line 20 {}\n", "x".repeat(200));
    for seen in &seen {
        assert!(seen.contains(&last), "{seen}");
        assert!(!seen.contains("Core") && !seen.contains("### 3."));
    }
    let count = |text: &str| seen.iter().filter(|s| s.contains(text)).count();
    assert_eq!(count("This is what will be done"), 1);
    assert_eq!(count("This is what the code does now"), 2);

    for call in &calls {
        assert_eq!(call["traces"], "", "{}", call["role"]);
        let shown = format!("{}{}{}", call["prompt"], call["args"], call["cwd"]);
        for name in ["control-list", "sdd-review", "rsdd-list", "{{"] {
            assert!(!shown.contains(name), "{shown}");
        }
        let prompt = call["prompt"].as_str().unwrap();
        if prompt.contains("## Unless you object") {
            assert!(prompt.contains("- At most 4 questions, most important first."));
            assert!(prompt.contains("- At most 20 lines in the list"));
        }
    }
    let task = read(&s.file("control-list", "coder-task.md"));
    assert!(task.contains(&last) && task.contains("**Answer:** Up to you."));
    assert!(task.contains("**Answer:** Round down to whole cents. Never go below zero.\n\nEvery line that the answer does not correct stands"), "{task}");
    let spec = read(&s.file("rsdd-list", "spec.md"));
    assert!(
        spec.contains("[keep, except what the answer corrects: change]"),
        "{spec}"
    );
    assert!(spec.contains("   Answer: Round down") && spec.contains(last.trim_end()));

    // The second reviewer knows the interview, not the specification.
    let reviews: Vec<&Value> = calls.iter().filter(|c| c["role"] == "reviewer").collect();
    assert_eq!(reviews.len(), 2);
    let after_interview = |c: &&&Value| {
        c["prompt"]
            .as_str()
            .unwrap()
            .ends_with("these answers count as settled.\n")
    };
    let second = reviews.iter().find(after_interview).unwrap();
    assert_eq!(reviews.iter().filter(after_interview).count(), 1);
    let given = second["given"].as_str().unwrap();
    assert!(
        given.contains("## Message 1\n\nHow should I round?"),
        "{given}"
    );
    assert!(given.contains("**Answer** (about it): Round down to whole cents."));
    assert!(given.contains("Can it go below zero?"));
    assert!(!given.contains("# Specification") && !given.contains("interview is over"));
    let first = reviews.iter().find(|c| !after_interview(c)).unwrap();
    assert_eq!(first["given"], "Add a discount to the shop.\n");

    // The start's sessions are included, as for rsdd.
    let total = summary(&s)["total"].clone();
    let own = json(&s.file("sdd-review", "run.json"))["sessions"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(
        total["sdd-review"]["sessions"].as_u64().unwrap() as usize,
        total["sdd-capped"]["sessions"].as_u64().unwrap() as usize + own
    );
    assert_eq!(total["rsdd-list"]["fixed"], 2);
}

#[test]
fn a_message_beyond_its_limits_is_sent_back_once_for_every_list_variant() {
    let s = Setup::new();
    let args = ["--variants", LISTS];
    s.ok("over-once", &args);
    let variants = ["rsdd-list", "control-list", "sdd-review"];
    for variant in variants {
        let record = json(&s.file(variant, "run.json"));
        let notes = record["notes"].to_string();
        assert!(notes.contains("output was sent back once: 6 questions; at most 4 are allowed; 25 lines in the list; at most 20 are allowed"), "{notes}");
        assert!(!notes.contains("still breaks"));
        assert_eq!(record["unanswered"].as_array().unwrap().len(), 0);
    }

    let s = Setup::new();
    s.ok("over,fixer-question", &args);
    for variant in variants {
        let record = json(&s.file(variant, "run.json"));
        assert!(record["notes"].to_string().contains("still breaks"));
        assert!(
            record["notes"]
                .to_string()
                .contains("5 lines of the list went beyond the limit")
        );
        // The list keeps its place, and nothing is left for the fixer.
        let questions = record["questions"].as_array().unwrap();
        assert_eq!(questions.len(), 5, "{variant}");
        assert_eq!(questions[4]["list_lines"], 20);
        let fixes = variant != "control-list";
        let unanswered = record["unanswered"].as_array().unwrap();
        assert_eq!(unanswered.len(), if fixes { 3 } else { 2 });
        if fixes {
            assert_eq!(unanswered[2]["asked"], "How to round?");
            let spec = read(&s.file(variant, "spec.md"));
            assert!(
                spec.contains("8. How to round?: The limit of questions is used up."),
                "{spec}"
            );
            assert!(!spec.contains("Line 21"));
        }
    }
}

#[test]
fn a_finished_output_directory_accepts_the_list_variants() {
    let s = Setup::new();
    s.ok("", &["--variants", "rsdd,control,sdd-capped"]);
    // As the version before the list variants wrote it.
    let setup_path = s.out.join("bench.json");
    let mut before = json(&setup_path);
    let hashes = before["sha256"].as_object_mut().unwrap();
    let all = hashes.len();
    hashes.retain(|key, _| !key.contains("list"));
    assert_eq!(all - hashes.len(), 7);
    write(&setup_path, &before.to_string());
    let finished = ["direct", "rsdd", "control", "sdd-capped"];
    let snapshot = || -> Vec<(String, std::time::SystemTime)> {
        finished
            .iter()
            .flat_map(|v| ["run.json", "score.json", "final.diff"].map(|f| s.file(v, f)))
            .map(|p| (read(&p), fs::metadata(&p).unwrap().modified().unwrap()))
            .collect()
    };
    let old = snapshot();
    let calls = s.calls().len();
    s.ok("", &["--variants", "rsdd-list,control-list,sdd-review"]);
    assert_eq!(snapshot(), old);
    let after = json(&setup_path);
    for (key, hash) in before["sha256"].as_object().unwrap() {
        assert_eq!(&after["sha256"][key], hash, "{key}");
    }
    assert_eq!(after["sha256"].as_object().unwrap().len(), all);
    // Reviewer, owner and fixer twice; asker, owner and coder once.
    assert_eq!(s.calls().len(), calls + 9);
    assert_eq!(summary(&s)["total"].as_object().unwrap().len(), 7);
}

#[test]
fn sdd_review_needs_a_finished_capped_interview() {
    let s = Setup::new();
    let refused = |extra: &[&str], what: &str| {
        let mut args = vec!["--model", "test-model", "--effort", "high"];
        args.extend(extra);
        let output = s.run("", &args);
        let error = String::from_utf8_lossy(&output.stderr).to_string();
        assert!(!output.status.success() && error.contains(what), "{error}");
    };
    let only = ["--variants", "sdd-review"];
    refused(&only, "missing or not finished: t1 run 1");
    assert!(s.calls().is_empty());
    s.ok("owner-fails", &["--variants", "sdd-capped,sdd-review"]);
    assert!(!s.file("sdd-review", "run.json").exists());
    refused(&only, "missing or not finished: t1 run 1");
    refused(
        &["--variants", "rsdd-list", "--question-limit", "1"],
        "--question-limit of 2",
    );
}

#[test]
fn control_review_starts_from_a_finished_list_and_knows_its_answers() {
    let s = Setup::new();
    let only = ["--variants", "control-review"];
    let args = [&["--model", "test-model", "--effort", "high"][..], &only].concat();
    let output = s.run("", &args);
    let error = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(!output.status.success());
    assert!(
        error.contains("control-review starts from finished control-list runs"),
        "{error}"
    );
    assert!(s.calls().is_empty());

    s.ok("", &["--variants", "control-list"]);
    let calls = s.calls().len();
    s.ok("", &only);
    // Reviewer, owner and fixer; the start is not repeated.
    let calls = s.calls().split_off(calls);
    assert_eq!(calls.len(), 3);
    assert_eq!(s.passes("control-review"), [true, true, true]);
    let review = calls.iter().find(|c| c["role"] == "reviewer").unwrap();
    assert!(
        review["prompt"]
            .as_str()
            .unwrap()
            .ends_with("these answers count as settled.\n")
    );
    assert_eq!(
        review["given"].as_str().unwrap(),
        read(&s.file("control-list", "coder-task.md"))
    );
    for call in &calls {
        let shown = format!("{}{}{}", call["prompt"], call["args"], call["cwd"]);
        assert!(!shown.contains("control-review"), "{shown}");
    }
}

/// The comparison is meant to test the timing, not the prompt.
#[test]
fn the_two_list_prompts_differ_only_where_the_timing_demands_it() {
    let eval = Path::new(env!("CARGO_MANIFEST_DIR")).join("../eval/prompts");
    let words = |name: &str| -> Vec<String> {
        let text = read(&eval.join(name));
        let body = text.split_once("\n---\n").unwrap().1.to_string();
        body.split_whitespace().map(str::to_string).collect()
    };
    let (before, after) = (words("list-before.md"), words("list-after.md"));
    // Longest common subsequence of the words.
    let mut row = vec![0; after.len() + 1];
    for a in &before {
        let mut diagonal = 0;
        for (i, b) in after.iter().enumerate() {
            let above = row[i + 1];
            row[i + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(row[i])
            };
            diagonal = above;
        }
    }
    let common = row[after.len()];
    assert!(before.len() - common <= 80, "{}", before.len() - common);
    assert!(after.len() - common <= 80, "{}", after.len() - common);
}
