#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

pub const BIN: &str = env!("CARGO_BIN_EXE_rsdd-eval");

pub const FAKE_AGENT: &str = r###"#!/usr/bin/env python3
import datetime
import json
import os
import sys
import uuid

argv = sys.argv[1:]
kind = "pi" if os.path.basename(sys.argv[0]).startswith("fake-pi") else "claude"
env = os.environ

if argv[:1] in (["--version"], ["-v"]):
    default = "9.9.9 (Claude Code)" if kind == "claude" else "1.10.0"
    print(env.get("FAKE_CLAUDE_VERSION") or env.get("FAKE_AGENT_VERSION") or default)
    sys.exit(0)


def value(flag):
    for i, arg in enumerate(argv):
        if arg == flag and i + 1 < len(argv):
            return argv[i + 1]
    return None


def stamp(offset):
    base = datetime.datetime(2026, 12, 1, 10, 0, 0, tzinfo=datetime.timezone.utc)
    return (base + datetime.timedelta(minutes=offset)).strftime("%Y-%m-%dT%H:%M:%S.000Z")


headless = "-p" in argv
resume = value("--resume") if kind == "claude" else None
sid = resume or value("--session-id") or str(uuid.uuid4())
if "--" in argv:
    prompt = argv[argv.index("--") + 1]
else:
    prompt = sys.stdin.read()

first = prompt.lstrip().splitlines()[0] if prompt.strip() else ""
if first.startswith("# coder"):
    role = "coder"
elif first.startswith("# reviewer"):
    role = "reviewer"
elif first.startswith("# extract"):
    role = "extract"
elif first.startswith("# grill"):
    role = "grill"
elif first.startswith("# normalize"):
    role = "normalize"
elif first.startswith("# group"):
    role = "group"
elif first.startswith("# merge"):
    role = "merge"
elif first.startswith("# match"):
    role = "match"
elif first.startswith("# silent"):
    role = "silent"
elif first.startswith("Your review breaks"):
    role = "resume"
elif first.startswith("# open decisions"):
    role = "open-decisions"
elif first.startswith("Your list breaks"):
    role = "open-decisions-resume"
else:
    role = "control"

log = env.get("FAKE_CLAUDE_LOG")
if log:
    os.makedirs(log, exist_ok=True)
    with open(os.path.join(log, "prompt.txt"), "w") as f:
        f.write(prompt)
    with open(os.path.join(log, "args.txt"), "w") as f:
        f.write("\n".join(argv) + "\n")
    with open(os.path.join(log, "cwd.txt"), "w") as f:
        f.write(os.getcwd() + "\n")
    with open(os.path.join(log, "env.txt"), "w") as f:
        f.write("".join(f"{k}={v}\n" for k, v in env.items()))
    with open(os.path.join(log, "calls.jsonl"), "a") as f:
        f.write(json.dumps({"kind": kind, "role": role, "args": argv, "cwd": os.getcwd(),
                            "prompt": prompt, "session": sid, "headless": headless}) + "\n")

responses = env.get("FAKE_RESPONSES", "")


def response(name, default):
    path = os.path.join(responses, name) if responses else ""
    if path and os.path.exists(path):
        with open(path) as f:
            return f.read()
    return default


def staged(label):
    for line in prompt.splitlines():
        if line.startswith(label + ": `"):
            return line[len(label) + 3:].rstrip().rstrip("`")
    raise SystemExit("no %s in the prompt" % label)


DEFAULT_REVIEW = """## Decisions to confirm

### 1. Retention period
- **Now:** keeps data forever (`src/app.txt:1`).
- **Risk:** storage grows without bound.
- **Question:** How long should data be kept?
- **Options:**
  - **Keep:** forever — nothing is deleted
  - **A:** 30 days — old data is deleted

### 2. Who may purge
- **Now:** anyone can purge (`src/app.txt:1`).
- **Risk:** data loss by other users.
- **Question:** Who may purge data?
- **Options:**
  - **Keep:** anyone — no checks
  - **A:** admins only — needs a role check

## Noticed, not asked
- nothing
"""

if role == "coder":
    for path, content in json.loads(response("coder.files.json", "{}")).items():
        full = os.path.join(os.getcwd(), path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w") as f:
            f.write(content)
    text = response("coder.md", "done")
elif role == "reviewer":
    text = response("reviewer.md", DEFAULT_REVIEW)
elif role == "resume":
    text = response("resume.md", DEFAULT_REVIEW)
elif role == "open-decisions":
    text = response("open-decisions.md", "")
elif role == "open-decisions-resume":
    text = response("open-decisions-resume.md", "")
elif role == "extract":
    text = response("extract.md", '{"questions": []}')
elif role == "normalize":
    with open(staged("Question")) as f:
        question = f.read()
    title = next((line for line in question.splitlines() if line.strip()), "")
    title = title.lstrip("#0123456789. ").strip()
    text = response("normalize.md", "**Decision:** %s\n**Options:**\n- one way\n- another way\n**Risk:** the wrong choice hurts users.\n" % title)
elif role == "group":
    with open(staged("List")) as f:
        items = json.load(f)
    by_decision = {}
    for item in items:
        by_decision.setdefault(item["decision"], []).append(item["id"])
    text = response("group.md", json.dumps({"groups": [{"name": name, "ids": ids}
                    for name, ids in by_decision.items() if len(ids) > 1]}))
elif role == "merge":
    with open(staged("Questions")) as f:
        items = json.load(f)
    text = response("merge.md", "**Decision:** One wording for %d questions about %s\n**Options:**\n- one way\n- another way\n**Risk:** the wrong choice hurts users.\n" % (len(items), items[0]["decision"]))
elif role == "match":
    text = response("match.md", '{"matches": []}')
elif role == "silent":
    with open(staged("Items")) as f:
        items = json.load(f)
    text = response("silent.md", json.dumps({"items": [{"item": i["item"], "verdict": "not decided",
                    "explanation": "the change does not touch it"} for i in items]}))
elif role == "grill":
    text = ""
else:
    text = response("control.md", "## Decisions to confirm\n\n### 1. Retention\n")

if env.get("FAKE_CLAUDE_TOUCH"):
    with open(env["FAKE_CLAUDE_TOUCH"], "w") as f:
        f.write("touched\n")

failed = bool(env.get("FAKE_CLAUDE_FAIL"))
if failed:
    text = "boom"

turns = [("user", prompt)]
if role == "grill" and not headless:
    for entry in json.loads(response("grill.turns.json", "[]")):
        turns.append((entry[0], entry[1]))
else:
    turns.append(("assistant", text))

if kind == "claude":
    home = env["CLAUDE_CONFIG_DIR"]
    os.makedirs(os.path.join(home, "projects", "fake"), exist_ok=True)
    path = os.path.join(home, "projects", "fake", sid + ".jsonl")
    with open(path, "a") as f:
        for i, (who, body) in enumerate(turns):
            if who == "assistant":
                message = {"role": who, "content": [{"type": "text", "text": body}]}
            elif who == "ask_tool":
                who = "assistant"
                message = {"role": who, "content": [{"type": "tool_use", "id": "t%d" % i,
                           "name": "AskUserQuestion",
                           "input": {"questions": [{"question": body}]}}]}
            elif who == "tool_answer":
                who = "user"
                message = {"role": who, "content": [{"type": "tool_result",
                           "tool_use_id": "t%d" % (i - 1), "content": body}]}
            else:
                message = {"role": who, "content": body}
            f.write(json.dumps({"type": who, "sessionId": sid, "timestamp": stamp(i),
                                "message": message}) + "\n")
        if role == "grill":
            f.write(json.dumps({"type": "user", "sessionId": sid, "timestamp": stamp(99),
                                "message": {"role": "user", "content": [
                                    {"type": "tool_result", "content": "x"}]}}) + "\n")
    if headless:
        print(json.dumps({"type": "result", "is_error": failed, "result": text, "session_id": sid}))
    sys.exit(1 if failed else 0)

session_dir = value("--session-dir")
os.makedirs(session_dir, exist_ok=True)
existing = [n for n in os.listdir(session_dir) if n.endswith("_" + sid + ".jsonl")]
path = os.path.join(session_dir, existing[0] if existing else "2026-12-01T10-00-00-000Z_" + sid + ".jsonl")
new_file = not existing
with open(path, "a") as f:
    if new_file:
        f.write(json.dumps({"type": "session", "version": 3, "id": sid, "timestamp": stamp(0),
                            "cwd": os.getcwd()}) + "\n")
    for i, (who, body) in enumerate(turns):
        content = [{"type": "text", "text": body}]
        if who == "ask_tool":
            who = "assistant"
            content = [{"type": "toolCall", "id": "t%d" % i, "name": "ask",
                        "arguments": {"question": body}}]
        elif who == "tool_answer":
            who = "toolResult"
        f.write(json.dumps({"type": "message", "id": str(i), "timestamp": stamp(i),
                            "message": {"role": who, "content": content}}) + "\n")
if headless:
    print(json.dumps({"type": "session", "version": 3, "id": sid, "timestamp": stamp(0), "cwd": os.getcwd()}))
    print(json.dumps({"type": "agent_start"}))
    print(json.dumps({"type": "message_end", "message": {"role": "assistant",
                      "content": [{"type": "text", "text": text}],
                      "stopReason": "error" if failed else "stop"}}))
    print(json.dumps({"type": "agent_settled", "aborted": False}))
sys.exit(1 if failed else 0)
"###;

pub const CONTROL_BRIEF: &str = "# Control brief\n\nHeader for humans about the evaluation.\n\n---\n\nTask: `{{TASK_FILE}}`\nRepository: `{{REPO_DIR}}`\n";
pub const CODER_BRIEF: &str =
    "# coder\nTask: `{{TASK_FILE}}`\nRepository: `{{REPO_DIR}}`\nProtected: {{PROTECTED_FILES}}\n";
pub const REVIEWER_BRIEF: &str =
    "# reviewer\nTask: `{{TASK_FILE}}`\nDiff: `{{DIFF_FILE}}`\nRepository: `{{REPO_DIR}}`\n";
pub const GRILL_PROMPT: &str = "# Grill prompt\n\nFor humans.\n\n---\n\n# grill\nTask: `{{TASK_FILE}}`\nRepository: `{{REPO_DIR}}`\n";
pub const EXTRACT_PROMPT: &str =
    "# Extract prompt\n\nFor humans.\n\n---\n\n# extract\nTurns: `{{TURNS_FILE}}`\n";

pub const NORMALIZER_BRIEF: &str = "# Normalizer brief\n\nFor humans.\n\n---\n\nRewrite one question.\n\nAfter all questions of a task are normalised, propose groups of the same decision.\nReturn the groups as lists.\n";
pub const NORMALIZE_PROMPT: &str = "# Normalize prompt\n\nFor humans.\n\n---\n\n# normalize\nTask: `{{TASK_FILE}}`\nQuestion: `{{QUESTION_FILE}}`\n";
pub const MERGE_PROMPT: &str = "# Merge prompt\n\nFor humans.\n\n---\n\n# merge\nTask: `{{TASK_FILE}}`\nQuestions: `{{LIST_FILE}}`\n";
pub const MATCH_PROMPT: &str = "# Match prompt\n\nFor humans.\n\n---\n\n# match\nTask: `{{TASK_FILE}}`\nItems: `{{ITEMS_FILE}}`\nQuestions: `{{QUESTIONS_FILE}}`\n";
pub const SILENT_PROMPT: &str = "# Silent prompt\n\nFor humans.\n\n---\n\n# silent\nTask: `{{TASK_FILE}}`\nItems: `{{ITEMS_FILE}}`\nDiff: `{{DIFF_FILE}}`\nRepository: {{REPO_DIR}}\n";
pub const GROUP_PROMPT: &str = "# Group prompt\n\nFor humans.\n\n---\n\n# group\nRules:\n{{GROUPING_RULES}}\nList: `{{LIST_FILE}}`\n";

pub struct Fixture {
    pub tmp: TempDir,
    pub root: PathBuf,
    pub rsdd: PathBuf,
    pub repo: PathBuf,
    pub skills: PathBuf,
    pub cache: PathBuf,
    pub log: PathBuf,
    pub inputs: PathBuf,
    pub responses: PathBuf,
    pub fake: PathBuf,
    pub fake_pi: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        make_writable(self.tmp.path());
    }
}

pub fn make_writable(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable(&entry.path());
            }
        }
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

pub fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Another test thread that forks while this process has the file open for
/// writing makes its first execution fail with ETXTBSY. So a child process
/// writes the executable, and this process never holds it open.
pub fn write_executable(path: &Path, text: &str) {
    let source = path.with_extension("source");
    write(&source, text);
    let status = Command::new("install")
        .args(["-m", "755"])
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn json(path: &Path) -> Value {
    serde_json::from_str(&read(path)).unwrap()
}

impl Fixture {
    pub fn new() -> Fixture {
        Fixture::with_agent("claude")
    }

    pub fn with_agent(agent: &str) -> Fixture {
        let tmp = TempDir::new().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("root");
        let rsdd = base.join("rsdd");
        let repo = base.join("repo");
        let skills = base.join("mattpocock-skills");
        let cache = base.join("cache");
        let log = base.join("log");
        let inputs = base.join("inputs");
        let responses = base.join("responses");
        let fake = base.join("bin/fake-claude");
        let fake_pi = base.join("bin/fake-pi");

        write(&rsdd.join("skills/rsdd/agents/coder.md"), CODER_BRIEF);
        write(&rsdd.join("skills/rsdd/agents/reviewer.md"), REVIEWER_BRIEF);
        write(&rsdd.join("skills/rsdd/agents/fixer.md"), "# fixer\n");
        write(&rsdd.join("skills/rsdd/SKILL.md"), "# rsdd\n");
        write(&rsdd.join("eval/control-brief.md"), CONTROL_BRIEF);
        write(&rsdd.join("eval/normalizer-brief.md"), NORMALIZER_BRIEF);
        write(&rsdd.join("eval/prompts/grill.md"), GRILL_PROMPT);
        write(&rsdd.join("eval/prompts/extract-grill.md"), EXTRACT_PROMPT);
        write(&rsdd.join("eval/prompts/normalize.md"), NORMALIZE_PROMPT);
        write(&rsdd.join("eval/prompts/group.md"), GROUP_PROMPT);
        write(&rsdd.join("eval/prompts/merge.md"), MERGE_PROMPT);
        write(&rsdd.join("eval/prompts/match.md"), MATCH_PROMPT);
        write(&rsdd.join("eval/prompts/silent.md"), SILENT_PROMPT);
        git(&rsdd, &["init", "-q"]);
        git(&rsdd, &["add", "."]);
        git(&rsdd, &["commit", "-q", "-m", "rsdd"]);

        write(
            &skills.join("skills/productivity/grill-me/SKILL.md"),
            "---\nname: grill-me\n---\nUse grilling.\n",
        );
        write(
            &skills.join("skills/productivity/grilling/SKILL.md"),
            "---\nname: grilling\n---\nAsk questions.\n",
        );
        write(&skills.join("skills/other/SKILL.md"), "# other\n");
        git(&skills, &["init", "-q"]);
        git(&skills, &["add", "."]);
        git(&skills, &["commit", "-q", "-m", "skills"]);

        write(&repo.join("src/app.txt"), "v1\n");
        git(&repo, &["init", "-q"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        write(&repo.join("src/app.txt"), "v2\n");
        git(&repo, &["commit", "-q", "-am", "second"]);

        for path in [&fake, &fake_pi] {
            write_executable(path, FAKE_AGENT);
        }
        fs::create_dir_all(&responses).unwrap();

        write(
            &root.join("eval.toml"),
            &format!(
                "agent = \"{agent}\"\nmodel = \"test-model\"\neffort = \"high\"\nrsdd_repo = \"{}\"\ngrill_skills = \"{}\"\n\n[agents.claude]\nbin = \"{}\"\n\n[agents.pi]\nbin = \"{}\"\nprovider = \"openai\"\n",
                rsdd.display(),
                skills.display(),
                fake.display(),
                fake_pi.display()
            ),
        );
        write(&inputs.join("task.md"), "Add retention to the app.\n");
        write(&inputs.join("reference.md"), "1. Retention period\n");
        write(&inputs.join("empty.md"), "  \n");

        Fixture {
            tmp,
            root,
            rsdd,
            repo,
            skills,
            cache,
            log,
            inputs,
            responses,
            fake,
            fake_pi,
        }
    }

    pub fn respond(&self, name: &str, text: &str) {
        write(&self.responses.join(name), text);
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .env("XDG_CACHE_HOME", &self.cache)
            .env("FAKE_CLAUDE_LOG", &self.log)
            .env("FAKE_RESPONSES", &self.responses)
            .env_remove("RSDD_EVAL_ROOT")
            .env_remove("FAKE_CLAUDE_TOUCH")
            .env_remove("FAKE_CLAUDE_FAIL")
            .env_remove("FAKE_CLAUDE_VERSION");
        command
    }

    pub fn with_stdin(&self, args: &[&str], stdin: &str) -> Output {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    pub fn cmd(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    pub fn ok(&self, args: &[&str]) -> String {
        let output = self.cmd(args);
        assert!(
            output.status.success(),
            "rsdd-eval {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    pub fn fails(&self, args: &[&str]) -> String {
        let output = self.cmd(args);
        assert!(!output.status.success(), "rsdd-eval {args:?} should fail");
        String::from_utf8_lossy(&output.stderr).to_string()
    }

    pub fn input(&self, name: &str) -> String {
        self.inputs.join(name).display().to_string()
    }

    pub fn init(&self, id: &str, base: &str) {
        let repo = self.repo.display().to_string();
        let task = self.input("task.md");
        let reference = self.input("reference.md");
        self.ok(&[
            "init",
            id,
            "--repo",
            &repo,
            "--base",
            base,
            "--task",
            &task,
            "--reference",
            &reference,
        ]);
    }

    pub fn task_dir(&self, id: &str) -> PathBuf {
        self.root.join("tasks").join(id)
    }

    pub fn manifest(&self, id: &str) -> Value {
        json(&self.task_dir(id).join("task.json"))
    }

    pub fn worktree(&self, id: &str, variant: &str) -> PathBuf {
        self.cache
            .join("rsdd-eval/worktrees")
            .join(id)
            .join(variant)
    }

    pub fn staging(&self, id: &str, variant: &str, role: &str) -> PathBuf {
        self.cache
            .join("rsdd-eval/staging")
            .join(id)
            .join(variant)
            .join(role)
    }

    pub fn calls(&self) -> Vec<Value> {
        let path = self.log.join("calls.jsonl");
        if !path.exists() {
            return Vec::new();
        }
        read(&path)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub fn args(&self) -> Vec<String> {
        read(&self.log.join("args.txt"))
            .lines()
            .map(str::to_string)
            .collect()
    }
}
