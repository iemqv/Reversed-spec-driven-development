mod common;

use std::path::PathBuf;

use serde_json::json;

use common::{Fixture, json, read, write};

const TASK: &str = "Add a sleep timer to the podcast player: the listener picks a time, and playback fades to silence when it is up.\n";

const MY_LIST: &str = "# My list\n\nWritten before any run.\n\n1. Whether the timer waits for the end of the episode.\n2. The volume after the fade.\n3. Whether time spent on pause counts.\n4. What shaking the phone does.\n";

const GRILL: &str = "# grill-me session\n\n## Question 1\nWhich lengths should the timer offer?\n\nAnswer: 15, 30 and 60 minutes.\n\n## Question 2\nCan the listener choose \"end of episode\" in place of a time?\n\n## Question 3\nShould the lock screen show the time left?\n\n## Question 4\nShould a chime play before the fade?\n\n## Question 5\nShould the timer start by itself at night?\n";

const CONTROL: &str = "### 1. Episode shorter than the timer\nPlay the next one or go quiet?\n\n### 2. Place of the button\nOn the player screen or in the menu?\n\n### 3. Lock screen\nShow the minutes left?\n\n### 4. Wording in the settings\n\"Sleep timer\" or \"Bedtime\"?\n";

const RSDD: &str = "## Decisions to confirm\n\n### 1. Length of the fade\n- **Now:** 20 seconds (`sleep_timer.py:1`).\n\n### 2. Episode ends before the time is up\n- **Now:** the next episode plays (`player.py:31`).\n\n### 3. New length picked while the timer runs\n- **Now:** the countdown starts over (`player.py:44`).\n\n### 4. Five more minutes\n- **Now:** added to the time left (`player.py:52`).\n\n### 5. Phone call during the countdown\n- **Now:** the countdown goes on (`player.py:60`).\n\n## Noticed, not asked\n- nothing\n";

const DIFF: &str = "diff --git a/sleep_timer.py b/sleep_timer.py\n--- a/sleep_timer.py\n+++ b/sleep_timer.py\n@@ -1,3 +1,16 @@\n+FADE_SECONDS = 20\n+SHAKE_SECONDS = 300\n+\n+def volume_at(left, full):\n+    return full * min(1, left / FADE_SECONDS)\n+\n+def after_shake(left):\n+    if left < FADE_SECONDS:\n+        return left + SHAKE_SECONDS\n+    return left\n+\n x = 1\n y = 2\n z = 3\n+w = 4\n+v = 5\ndiff --git a/docs/listening.md b/docs/listening.md\n--- /dev/null\n+++ b/docs/listening.md\n@@ -0,0 +1,3 @@\n+# Sleep timer\n+\n+After a fade the volume slider is back at its old level the next time you press play.\n";

const BLIND_TEXTS: [&str; 12] = [
    "Which lengths the timer offers.",
    "How long the fade to silence takes.",
    "What the timer does when an episode ends before the time is up.",
    "Whether the listener can choose the end of the episode in place of a time.",
    "Where the timer button is placed.",
    "Whether the lock screen shows the time left.",
    "What a running timer does when the listener picks a new length or asks for five more minutes.",
    "Whether a chime plays before the fade.",
    "What the timer is called in the settings.",
    "What the countdown does during a phone call.",
    "Whether the timer starts by itself at night.",
    "Whether listening statistics show timer use.",
];

const IMPORTANT: [usize; 5] = [2, 3, 4, 7, 10];

fn blind_md() -> String {
    let mut text = String::from("# Blind questions\n\n");
    for (index, decision) in BLIND_TEXTS.iter().enumerate() {
        text.push_str(&format!(
            "{}. **Decision:** {decision}\n   **Risk:** the wrong choice wakes the listener.\n\n",
            index + 1
        ));
    }
    text
}

fn marks_md() -> String {
    let mut text = String::from("# Marks\n\n| Question | Mark |\n| --- | --- |\n");
    for number in 1..=12 {
        let mark = if IMPORTANT.contains(&number) {
            "important"
        } else {
            "not important"
        };
        text.push_str(&format!("| {number} | {mark} |\n"));
    }
    text
}

fn key_json() -> String {
    json!({
        "1": ["G1"],
        "2": ["R1"],
        "3": ["K1", "R2"],
        "4": "grill-2",
        "5": ["K2"],
        "6": ["G3", "K3"],
        "7": [{"variant": "rsdd", "question": 3}, {"variant": "rsdd", "question": 4}],
        "8": ["G4"],
        "9": ["K4"],
        "10": ["R5"],
        "11": ["G5"],
        "12": ["G6"]
    })
    .to_string()
}

fn bundle(fx: &Fixture) -> PathBuf {
    let dir = fx.inputs.join("task-01");
    write(&dir.join("task.md"), TASK);
    write(&dir.join("my-list.md"), MY_LIST);
    write(&dir.join("grill.md"), GRILL);
    write(&dir.join("control.md"), CONTROL);
    write(&dir.join("rsdd.md"), RSDD);
    write(&dir.join("rsdd.diff"), DIFF);
    write(&dir.join("blind.md"), &blind_md());
    write(&dir.join("marks.md"), &marks_md());
    write(&dir.join("key.json"), &key_json());
    write(
        &dir.join("notes.md"),
        "# Notes\n\nK1 and R2 share one blind question.\n",
    );
    dir
}

const TASK_01_PRIMARY: &str = "| Variant | Asked | Important | Share important |\n| --- | ---: | ---: | ---: |\n| grill-me | 6 | 1 | 17% |\n| control | 4 | 1 | 25% |\n| RSDD | 4 | 4 | 100% |\n";

fn import_args(dir: &std::path::Path) -> Vec<String> {
    [
        "import",
        "t01",
        "--from",
        &dir.display().to_string(),
        "--order",
        "G,R,K",
        "--model",
        "model-k9",
        "--agent",
        "pi",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn imported() -> Fixture {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let dir = bundle(&fx);
    let args = import_args(&dir);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = fx.ok(&args);
    assert!(
        out.contains("task t01 (index 1) imported: 15 source questions, 12 blind questions, 5 marked important"),
        "{out}"
    );
    assert!(
        out.contains("grill-6 of grill were not located in grill.md"),
        "{out}"
    );
    fx
}

#[test]
fn import_stores_raw_files_and_canonical_derived_files() {
    let fx = imported();
    let dir = fx.task_dir("t01");
    let manifest = fx.manifest("t01");
    assert_eq!(manifest["source"]["kind"], "import");
    assert_eq!(manifest["source"]["repo"], json!(null));
    assert_eq!(manifest["source"]["base"], json!(null));
    assert_eq!(
        manifest["actual_order"],
        json!(["grill", "rsdd", "control"])
    );
    assert_eq!(
        manifest["variant_order"],
        json!(["grill", "rsdd", "control"])
    );
    assert_eq!(manifest["runs"]["rsdd"]["attempts"][0]["state"], "done");
    assert_eq!(
        manifest["runs"]["rsdd"]["attempts"][0]["started_at"],
        json!(null)
    );
    assert_eq!(manifest["marking"]["lock"]["important"], 5);
    assert_eq!(manifest["blind"]["groups_from"], "import");
    assert_eq!(manifest["import"]["model"], "model-k9");
    assert_eq!(
        manifest["import"]["files"]["my-list.md"],
        "sealed/reference.md"
    );
    assert_eq!(
        manifest["import"]["files"]["rsdd.diff"],
        "runs/rsdd/001/raw/rsdd.diff"
    );

    assert_eq!(read(&dir.join("sealed/reference.md")), MY_LIST);
    assert_eq!(read(&dir.join("runs/rsdd/001/raw/rsdd.diff")), DIFF);
    assert_eq!(read(&dir.join("public/import/marks.md")), marks_md());
    assert_eq!(read(&dir.join("sealed/import/key.json")), key_json());
    assert_eq!(
        read(&dir.join("sealed/import/notes.md")),
        "# Notes\n\nK1 and R2 share one blind question.\n"
    );
    let raw = dir.join("runs/grill/001/raw/grill.md");
    assert!(std::fs::metadata(&raw).unwrap().permissions().readonly());

    let key = json(&dir.join("sealed/key.json"));
    assert_eq!(
        key["questions"][2],
        json!({"number": 3, "sources": ["control-1", "rsdd-2"]})
    );
    assert_eq!(key["questions"][6]["sources"], json!(["rsdd-3", "rsdd-4"]));
    let marks = read(&dir.join("public/marks.md"));
    assert!(marks.contains("rater.kind: human\n"), "{marks}");
    assert!(marks.contains("\n2: important\n"), "{marks}");
    assert!(marks.contains("\n12: not important\n"), "{marks}");
    let blind = read(&dir.join("public/blind.md"));
    assert!(
        blind.contains("\n## 3\n\n**Decision:** What the timer does when an episode ends before the time is up.\n**Risk:** the wrong choice wakes the listener.\n"),
        "{blind}"
    );

    let rsdd = json(&dir.join("runs/rsdd/001/questions.json"));
    assert_eq!(rsdd["model"], "model-k9");
    assert_eq!(rsdd["agent_version"], json!(null));
    assert_eq!(rsdd["sessions"], json!([]));
    assert_eq!(rsdd["questions"].as_array().unwrap().len(), 5);
    assert!(
        rsdd["questions"][1]["text"]
            .as_str()
            .unwrap()
            .starts_with("### 2. Episode ends before the time is up")
    );
    let control = json(&dir.join("runs/control/001/questions.json"));
    assert_eq!(control["questions"][3]["source"]["lines"], json!([10, 11]));
    let grill = json(&dir.join("runs/grill/001/questions.json"));
    assert_eq!(grill["questions"][5]["text"], "");

    let status = fx.ok(&["status", "t01"]);
    assert!(
        status.contains("base not recorded in no recorded repository"),
        "{status}"
    );
    assert!(status.contains("marks: locked"), "{status}");
    assert!(status.contains("next: rsdd-eval match t01"), "{status}");

    let err = fx.fails(&["run", "t01", "grill"]);
    assert!(err.contains("has already run"), "{err}");
    let err = fx.fails(&["mark", "t01"]);
    assert!(err.contains("locked"), "{err}");
}

#[test]
fn re_scoring_an_imported_task_reproduces_its_primary_table() {
    let fx = imported();
    fx.respond(
        "match.md",
        &json!({"matches": [
            {"item": 1, "question": 3, "type": "partial", "reading": "strict", "reason": "playing the next episode means the timer does not wait"},
            {"item": 1, "question": 4, "type": "partial", "reading": "strict", "reason": "the end of the episode as a choice is one way to wait for it"},
            {"item": 3, "question": 10, "type": "partial", "reading": "lenient", "reason": "a call pauses playback while the countdown goes on"},
            {"item": 1, "question": 7, "type": "partial", "reading": "lenient", "reason": "five more minutes may be enough to reach the end"}
        ]})
        .to_string(),
    );
    fx.ok(&["match", "t01"]);
    let prompt = fx
        .calls()
        .into_iter()
        .find(|c| c["role"] == "match")
        .unwrap()["prompt"]
        .as_str()
        .unwrap()
        .to_string();
    let questions_path = prompt
        .lines()
        .find_map(|l| l.strip_prefix("Questions: `"))
        .unwrap()
        .trim_end_matches('`')
        .to_string();
    let staged = read(std::path::Path::new(&questions_path));
    assert!(
        staged.contains("What the countdown does during a phone call."),
        "{staged}"
    );
    assert!(
        !staged.contains("rsdd") && !staged.contains("grill"),
        "{staged}"
    );

    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 2, "verdict": "partly", "explanation": "The listening guide says the slider returns to its old level.", "evidence": [{"path": "docs/listening.md", "line": 3}]},
          {"item": 3, "verdict": "not decided", "explanation": "The countdown goes on during a call, which the reviewer asked about."},
          {"item": 4, "verdict": "decided silently", "explanation": "A shake adds five minutes, but only once the fade has begun.", "evidence": [{"path": "sleep_timer.py", "line": 8}, {"path": "sleep_timer.py", "line": 24}]}
        ]}"#,
    );
    let out = fx.ok(&["silent", "t01", "--accept-proposal"]);
    assert!(out.contains("diff only"), "{out}");
    let call = fx
        .calls()
        .into_iter()
        .find(|c| c["role"] == "silent")
        .unwrap();
    assert!(
        call["prompt"]
            .as_str()
            .unwrap()
            .contains("Repository: not available; use the diff only")
    );
    assert!(!fx.task_dir("t01").join("scoring/rsdd-files.json").exists());

    let out = fx.ok(&["report", "t01", "--accept-proposals"]);
    assert!(
        out.contains("t01 grill-me: asked 6, important 1, share 17%"),
        "{out}"
    );
    let report = read(&fx.task_dir("t01").join("scoring/report.md"));
    assert!(report.contains(TASK_01_PRIMARY), "{report}");
    assert!(
        report.contains("15 source questions became 12 blind questions"),
        "{report}"
    );
    assert!(
        report.contains("decision + risk, no code references"),
        "{report}"
    );
    assert!(
        report.contains("| Model | `model-k9`, a fresh session per variant |"),
        "{report}"
    );
    assert!(
        report.contains("| Base commit | not recorded |"),
        "{report}"
    );
    assert!(
        report.contains("Important blind question 3 (What the timer does when an episode ends before the time is up) was asked by control and RSDD and counts for both."),
        "{report}"
    );
    assert!(
        report.contains("| grill-me | 1 | 0 |\n| control | 1 | 0 |\n| RSDD | 1 | 3 |\n"),
        "{report}"
    );
    assert!(
        report.contains("RSDD's \"not on the list\" count drops from 3 to 1"),
        "{report}"
    );
    assert!(
        report.contains("3 of the 4 reference items were not asked about by any variant"),
        "{report}"
    );
    assert!(
        report.contains("- **Item 4, What shaking the phone does.** Decided silently. A shake adds five minutes, but only once the fade has begun. Evidence: `sleep_timer.py:8` (a changed line in rsdd.diff), `sleep_timer.py:24` (not checked: no snapshot of the rsdd worktree)."),
        "{report}"
    );
    assert!(
        report.contains(
            "The blind questions showed Decision and Risk, not the Decision, Options and Risk"
        ),
        "{report}"
    );
    assert!(
        report.contains("This task was run by hand and imported."),
        "{report}"
    );
    assert!(
        report.contains("recorded in `sealed/import/notes.md`"),
        "{report}"
    );
    assert!(!report.contains("extract-grill"), "{report}");
    assert!(report.contains("`sealed/import/key.json`"), "{report}");

    let scoring = json(&fx.task_dir("t01").join("scoring/scoring.json"));
    assert_eq!(scoring["shared_important"], json!([3]));
    assert_eq!(scoring["rsdd_found_missed_by_grill"], 4);
    assert_eq!(scoring["blind_parts"], json!(["Decision", "Risk"]));

    let err = fx.fails(&["clean", "t02"]);
    assert!(err.contains("does not exist"), "{err}");
    let out = fx.ok(&["clean", "t01"]);
    assert!(out.contains("removed"), "{out}");
}

#[test]
fn import_refuses_incomplete_or_inconsistent_bundles() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let dir = bundle(&fx);
    let args = import_args(&dir);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    std::fs::remove_file(dir.join("my-list.md")).unwrap();
    let err = fx.fails(&args);
    assert!(err.contains("missing my-list.md"), "{err}");
    write(&dir.join("my-list.md"), "  \n");
    let err = fx.fails(&args);
    assert!(err.contains("reference list is required"), "{err}");
    write(&dir.join("my-list.md"), MY_LIST);

    write(
        &dir.join("marks.md"),
        &marks_md().replace("| 7 | important |\n", ""),
    );
    let err = fx.fails(&args);
    assert!(err.contains("question(s) 7"), "{err}");
    write(&dir.join("marks.md"), &marks_md());

    write(
        &dir.join("key.json"),
        &key_json().replace("\"G6\"", "\"G5\""),
    );
    let err = fx.fails(&args);
    assert!(err.contains("grill-5 more than once"), "{err}");
    write(&dir.join("key.json"), &key_json());

    let mut bad = args.clone();
    let position = bad.iter().position(|a| *a == "G,R,K").unwrap();
    bad[position] = "G,R";
    let err = fx.fails(&bad);
    assert!(err.contains("--order"), "{err}");
    assert!(!fx.task_dir("t01").exists());

    fx.ok(&args);
    let err = fx.fails(&args);
    assert!(err.contains("already exists"), "{err}");
    let mut second = args.clone();
    second[1] = "t02";
    let out = fx.ok(&second);
    assert!(out.contains("(index 2)"), "{out}");
    assert!(
        out.contains("while the order table gives rsdd control grill for index 2"),
        "{out}"
    );
    assert_eq!(
        fx.manifest("t02")["variant_order"],
        json!(["rsdd", "control", "grill"])
    );
}

const HAND_GRILL: &str = "1. Does the countdown go on while playback is paused? Recommendation: no, it waits.\n\n1 (live). Does the countdown go on while playback is paused?\n\n2. Can the timer start by itself every evening? Recommendation: not in this version.\n\n3. Should a chime play before the fade? Recommendation: no sound at all.\n";

const HAND_CONTROL: &str = "## Points to agree\n\n### 1. Place of the button\n\n- **Now:** the timer is in the player menu.\n\n- **Question:** should it be on the player screen?\n\n### 2. Episode shorter than the timer\n\n- **Now:** the next episode plays.\n\n- **Question:** should playback go quiet at the end of the episode?\n";

const HAND_BLIND: &str = "1. **Решение:** Does the countdown go on while playback is paused?  \n**Риск:** the sound fades minutes after the listener comes back. Важный\n\n2. **Решение:** Can the timer start by itself every evening?  \n**Риск:** a listener who is awake loses the sound. Неважный\n\n3. **Решение:** What happens when an episode ends before the time is up?  \n**Риск:** a loud intro wakes the listener. Важный\n\n4. **Решение:** Is the timer button on the player screen or in the menu?  \n**Риск:** few people find it. Неважный\n\n5. **Решение:** Does a chime play before the fade?  \n**Риск:** the chime itself is a disturbance. Неважный\n\n6. **Решение:** How long does the fade take?  \n**Риск:** a short fade is as jarring as a cut. Важный\n";

const HAND_MARKS: &str = "1. Важный\n2. Неважный\n3. Важный\n4. Неважный\n5. Неважный\n6. Важный\n";

fn hand_key() -> String {
    json!({
        "1": [{"source": "grill.md", "question": 1}, {"source": "grill.md", "question": 1, "variant": "live"}],
        "2": [{"source": "grill.md", "question": 2}],
        "3": [{"source": "control.md", "question": 2}, {"source": "rsdd.md", "question": 2}],
        "4": [{"source": "control.md", "question": 1}],
        "5": [{"source": "grill.md", "question": 3}],
        "6": [{"source": "rsdd.md", "question": 1}]
    })
    .to_string()
}

const HAND_PRIMARY: &str = "| Variant | Asked | Important | Share important |\n| --- | ---: | ---: | ---: |\n| grill-me | 3 | 1 | 33% |\n| control | 2 | 1 | 50% |\n| RSDD | 2 | 2 | 100% |\n";

#[test]
fn a_hand_bundle_with_inline_marks_and_file_keyed_sources_is_imported_and_scored() {
    let fx = Fixture::new();
    fx.ok(&["freeze"]);
    let dir = fx.inputs.join("hand");
    write(&dir.join("task.md"), TASK);
    write(&dir.join("my-list.md"), MY_LIST);
    write(&dir.join("grill.md"), HAND_GRILL);
    write(&dir.join("control.md"), HAND_CONTROL);
    write(&dir.join("rsdd.md"), RSDD);
    write(&dir.join("rsdd.diff"), DIFF);
    write(&dir.join("blind.md"), HAND_BLIND);
    write(&dir.join("marks.md"), HAND_MARKS);
    write(&dir.join("key.json"), &hand_key());
    let base = "0123456789abcdef0123456789abcdef01234567";
    let from = dir.display().to_string();
    let args = [
        "import", "t01", "--from", &from, "--order", "R,K,G", "--model", "m-1", "--agent", "pi",
        "--base", base,
    ];

    write(
        &dir.join("marks.md"),
        &HAND_MARKS.replace("2. Неважный", "2. Важный"),
    );
    let err = fx.fails(&args);
    assert!(err.contains("mark for question 2 that differs"), "{err}");
    write(
        &dir.join("marks.md"),
        &HAND_MARKS.replace("5. Неважный", "5. не очень важно"),
    );
    let err = fx.fails(&args);
    assert!(
        err.contains("marks.md line 5 is unclear: `5. не очень важно`"),
        "{err}"
    );
    write(&dir.join("marks.md"), HAND_MARKS);

    let out = fx.ok(&args);
    assert!(
        out.contains("imported: 8 source questions, 6 blind questions, 3 marked important"),
        "{out}"
    );
    assert!(
        out.contains("grill-1 2 times under blind question 1; each occurrence counts"),
        "{out}"
    );
    assert!(out.contains("blind.md carries the marks inline"), "{out}");
    assert!(!out.contains("were not located"), "{out}");

    let task = fx.task_dir("t01");
    assert_eq!(fx.manifest("t01")["source"]["base"], base);
    let blind = read(&task.join("public/blind.md"));
    assert!(
        !blind.contains("Важный") && !blind.contains("Неважный"),
        "{blind}"
    );
    assert!(
        blind.contains("**Риск:** a loud intro wakes the listener."),
        "{blind}"
    );
    let key = json(&task.join("sealed/key.json"));
    assert_eq!(
        key["questions"][0]["sources"],
        json!(["grill-1", "grill-1"])
    );
    let grill = json(&task.join("runs/grill/001/questions.json"));
    assert_eq!(grill["questions"].as_array().unwrap().len(), 3);
    assert!(
        grill["questions"][0]["text"]
            .as_str()
            .unwrap()
            .contains("1 (live).")
    );
    let control = json(&task.join("runs/control/001/questions.json"));
    assert!(
        control["questions"][1]["text"]
            .as_str()
            .unwrap()
            .contains("Episode shorter than the timer")
    );

    fx.respond(
        "match.md",
        &json!({"matches": [
            {"item": 3, "question": 1, "type": "partial", "reading": "strict", "reason": "both are about the countdown during a pause"},
            {"item": 1, "question": 3, "type": "partial", "reading": "strict", "reason": "only the case of a short episode"}
        ]})
        .to_string(),
    );
    fx.ok(&["match", "t01"]);
    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 2, "verdict": "partly", "explanation": "The listening guide says the slider returns to its old level.", "evidence": [{"path": "docs/listening.md", "line": 3}]},
          {"item": 3, "verdict": "not decided", "explanation": "The diff has no code for a pause."},
          {"item": 4, "verdict": "decided silently", "explanation": "A shake adds five minutes, but only once the fade has begun.", "evidence": [{"path": "sleep_timer.py", "line": 8}]}
        ]}"#,
    );
    fx.ok(&["silent", "t01", "--accept-proposal"]);
    fx.ok(&["report", "t01", "--accept-proposals"]);
    let report = read(&task.join("scoring/report.md"));
    assert!(report.contains(HAND_PRIMARY), "{report}");
    assert!(
        report.contains("8 source questions became 6 blind questions"),
        "{report}"
    );
    assert!(
        report.contains("| Base commit | `0123456` for all three variants |"),
        "{report}"
    );
    assert!(
        report.contains("decision + risk, no code references"),
        "{report}"
    );
}
