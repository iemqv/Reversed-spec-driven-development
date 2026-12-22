mod common;

use std::path::PathBuf;

use serde_json::json;

use common::{Fixture, json, read, write};

const TASK: &str = "The same ringed bird can end up as several separate sighting records. Find out why and fix it.\n";

const MY_LIST: &str = "# My list\n\nWritten before any run.\n\n1. Merging different sets of sightings and photos.\n2. Which bird key to use.\n3. Sightings without a ring number.\n4. Keys for resident and migrant birds.\n";

const GRILL: &str = "# grill-me session\n\n## Question 1\nShould duplicates be detected on import?\n\nAnswer: yes.\n\n## Question 2\nIs the ring number unique per bird?\n\n## Question 3\nShould the old entries be deleted?\n\n## Question 4\nWhich import formats are used?\n\n## Question 5\nShould the cleanup run nightly?\n";

const CONTROL: &str = "### 1. Linking sightings without a ring number\nBy site and observer code?\n\n### 2. Logging of merges\nShould merges be logged?\n\n### 3. Old entries\nDelete or keep them?\n\n### 4. Report format\nWhich format?\n";

const RSDD: &str = "## Decisions to confirm\n\n### 1. Spaces inside ring numbers\n- **Now:** removed (`ring_number.py:5`).\n\n### 2. Sightings without a ring number\n- **Now:** linked by site (`ring_number.py:9`).\n\n### 3. Several old entries\n- **Now:** import stops (`import.py:20`).\n\n### 4. Rename existing entry\n- **Now:** renamed (`import.py:22`).\n\n### 5. Invalid ring numbers\n- **Now:** kept (`ring_number.py:12`).\n\n## Noticed, not asked\n- nothing\n";

const DIFF: &str = "diff --git a/ring_number.py b/ring_number.py\n--- a/ring_number.py\n+++ b/ring_number.py\n@@ -1,3 +1,14 @@\n+import re\n+RING_SHAPE = re.compile(r\"^[A-Z]{2}\\d{6}$\")\n+\n+def normalise(value):\n+    value = value.strip()\n+    if RING_SHAPE.match(value.replace(\" \", \"\")):\n+        return value.replace(\" \", \"\")\n+    return value\n+\n x = 1\n y = 2\n z = 3\n+w = 4\n+v = 5\ndiff --git a/docs/field-guide.md b/docs/field-guide.md\n--- /dev/null\n+++ b/docs/field-guide.md\n@@ -0,0 +1,3 @@\n+# Duplicates\n+\n+A colony and its sub-colony with the same site code resolve to the colony record.\n";

const BLIND_TEXTS: [&str; 12] = [
    "Whether duplicates are detected when data is imported.",
    "How spaces inside ring numbers are treated.",
    "How a sighting without a ring number is linked to a bird.",
    "Whether a ring number identifies one bird.",
    "Whether merges are logged.",
    "What happens to old duplicate entries.",
    "What happens when several old entries exist or an entry is renamed.",
    "Which import formats are supported.",
    "Which report format is used.",
    "How invalid ring numbers are handled.",
    "When the cleanup runs.",
    "Who is told about merges.",
];

const IMPORTANT: [usize; 5] = [2, 3, 4, 7, 10];

fn blind_md() -> String {
    let mut text = String::from("# Blind questions\n\n");
    for (index, decision) in BLIND_TEXTS.iter().enumerate() {
        text.push_str(&format!(
            "{}. **Decision:** {decision}\n   **Risk:** the wrong choice corrupts survey data.\n\n",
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
    write(&dir.join("notes.md"), "# Notes\n\nMerged K1 and R2.\n");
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
        "# Notes\n\nMerged K1 and R2.\n"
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
        blind.contains("\n## 3\n\n**Decision:** How a sighting without a ring number is linked to a bird.\n**Risk:** the wrong choice corrupts survey data.\n"),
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
            .starts_with("### 2. Sightings without a ring number")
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
            {"item": 1, "question": 3, "type": "partial", "reading": "strict", "reason": "linking a sighting decides which entry it attaches to"},
            {"item": 1, "question": 4, "type": "partial", "reading": "strict", "reason": "a unique ring number decides which entries merge"},
            {"item": 3, "question": 10, "type": "partial", "reading": "lenient", "reason": "an invalid ring number can be read as a missing one"},
            {"item": 1, "question": 7, "type": "partial", "reading": "lenient", "reason": "merging existing entries relates to merging their sightings"}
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
        staged.contains("How invalid ring numbers are handled."),
        "{staged}"
    );
    assert!(
        !staged.contains("rsdd") && !staged.contains("grill"),
        "{staged}"
    );

    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 2, "verdict": "partly", "explanation": "The field guide resolves a sub-colony to its colony record.", "evidence": [{"path": "docs/field-guide.md", "line": 3}]},
          {"item": 3, "verdict": "not decided", "explanation": "Sightings are linked by site, which the reviewer asked about."},
          {"item": 4, "verdict": "decided silently", "explanation": "Spaces are removed only from rings of two letters and six digits.", "evidence": [{"path": "ring_number.py", "line": 6}, {"path": "ring_number.py", "line": 20}]}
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
        report.contains("Important blind question 3 (How a sighting without a ring number is linked to a bird) was asked by control and RSDD and counts for both."),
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
        report.contains("- **Item 4, Keys for resident and migrant birds.** Decided silently. Spaces are removed only from rings of two letters and six digits. Evidence: `ring_number.py:6` (a changed line in rsdd.diff), `ring_number.py:20` (not checked: no snapshot of the rsdd worktree)."),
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

const HAND_GRILL: &str = "1. Which details are enough to merge two bird records? Recommendation: ring number and species.\n\n1 (live). Which details are enough to merge two bird records?\n\n2. What happens to records with conflicting details? Recommendation: keep them apart.\n\n3. How are existing duplicates cleaned up? Recommendation: rebuild the log.\n";

const HAND_CONTROL: &str = "## Points to agree\n\n### 1. Same nickname, different ring numbers\n\n- **Now:** records are unique by ring number.\n\n- **Question:** what makes two such records one bird?\n\n### 2. Sighting without a ring number\n\n- **Now:** linked by site only.\n\n- **Question:** when may it be linked by site and observer code?\n";

const HAND_BLIND: &str = "1. **Решение:** Which details are enough to merge two bird records automatically?  \n**Риск:** another bird's sightings end up in the entry. Важный\n\n2. **Решение:** How are records with conflicting details handled?  \n**Риск:** two birds get mixed up. Неважный\n\n3. **Решение:** When may a sighting without a ring number be linked by site and observer code?  \n**Риск:** one wrong sighting moves many others. Важный\n\n4. **Решение:** What makes two records with the same nickname but different ring numbers one bird?  \n**Риск:** another bird's log is merged in. Неважный\n\n5. **Решение:** How are duplicates that already exist cleaned up?  \n**Риск:** old counts keep the duplicates. Неважный\n\n6. **Решение:** Are existing entries whose ring numbers differ only in spaces merged?  \n**Риск:** part of a bird's log stays hidden. Важный\n";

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
        blind.contains("**Риск:** one wrong sighting moves many others."),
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
            .contains("Sighting without a ring number")
    );

    fx.respond(
        "match.md",
        &json!({"matches": [
            {"item": 2, "question": 1, "type": "partial", "reading": "strict", "reason": "merging records touches the bird key"},
            {"item": 3, "question": 3, "type": "partial", "reading": "strict", "reason": "one missing-ring case"}
        ]})
        .to_string(),
    );
    fx.ok(&["match", "t01"]);
    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 1, "verdict": "not decided", "explanation": "The fix renames one old entry."},
          {"item": 2, "verdict": "partly", "explanation": "The field guide resolves a sub-colony to its colony record.", "evidence": [{"path": "docs/field-guide.md", "line": 3}]},
          {"item": 4, "verdict": "decided silently", "explanation": "Spaces are removed only from rings of two letters and six digits.", "evidence": [{"path": "ring_number.py", "line": 6}]}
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
