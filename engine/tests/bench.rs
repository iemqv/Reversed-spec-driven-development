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
             "importance": "important" if found else "uncovered",
             "revealed": [{"id": rid, "extent": "full"} for rid, _ in found]}
    return entry


if role == "coder":
    implement(slurp(path("Task")))
    text = "done"
elif role == "reviewer":
    text = "## Decisions to confirm\n\n" + question(1, "zero", "Keep") + question(2, "colour", "Keep")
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
elif role == "grill":
    if prompt.startswith("The interview is over"):
        text = "\n".join(memory["heard"])
    else:
        heard = memory.setdefault("heard", [])
        if resumed:
            heard.append(prompt)
        asks = ["How should I round?", "Can it go below zero?"]
        text = asks[len(heard)] if len(heard) < 2 else "Thanks, that is all."
        if "endless" in flags:
            text = "And what about the colour?"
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
        elif asked.startswith("### 1."):
            answers = [answer(n + 1, part) for n, part in enumerate(re.split(r"(?m)^### \d+\. ", asked)[1:])]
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
                        "settings": slurp(os.path.join(home, "settings.json")), "remotes": remotes, "traces": traces,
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
            "skills/rsdd/agents/coder.md",
            "skills/rsdd/agents/reviewer.md",
            "skills/rsdd/agents/fixer.md",
            "eval/control-brief.md",
            "eval/prompts/grill.md",
            "eval/bench/owner.md",
            "eval/bench/spec.md",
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
    assert_eq!(total["rsdd"]["important"], 1);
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
        report.contains("| R2. Floor | repo | no | no | 0/1 | 1/1 · R 1 | 0/1 | 1/1 · R 1 |"),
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
