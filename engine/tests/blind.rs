mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use serde_json::{Value, json};

use common::{Fixture, json, read, write};

const TURNS: &str = r#"[
  ["assistant", "1. How long should data be kept?\n2. Should purged data be archived first?"],
  ["user", "90 days; yes"],
  ["assistant", "Thanks."]
]"#;

const EXTRACT: &str = r#"{"questions": [
  {"turn": 2, "text": "1. How long should data be kept?"},
  {"turn": 2, "text": "2. Should purged data be archived first?"}
]}"#;

const CONTROL: &str =
    "## Decisions to confirm\n\n### 1. Retention period\n- **Question:** How long?\n";

fn collected() -> Fixture {
    let fx = Fixture::new();
    fx.respond("grill.turns.json", TURNS);
    fx.respond("extract.md", EXTRACT);
    fx.respond("control.md", CONTROL);
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    for variant in ["grill", "rsdd", "control"] {
        fx.ok(&["run", "t1", variant]);
        fx.ok(&["collect", "t1", variant]);
    }
    fx
}

fn calls_of(fx: &Fixture, role: &str) -> Vec<Value> {
    fx.calls()
        .into_iter()
        .filter(|c| c["role"] == role)
        .collect()
}

fn ids(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn normalize_refuses_until_every_variant_is_collected() {
    let fx = Fixture::new();
    fx.respond("grill.turns.json", TURNS);
    fx.respond("extract.md", EXTRACT);
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    fx.ok(&["run", "t1", "grill"]);
    fx.ok(&["collect", "t1", "grill"]);
    let err = fx.fails(&["blind", "normalize", "t1"]);
    assert!(
        err.contains("variant control of task t1 is not collected"),
        "{err}"
    );
    assert!(calls_of(&fx, "normalize").is_empty());
}

#[test]
fn normalize_runs_one_blind_session_per_question_and_reuses_finished_ones() {
    let fx = collected();
    let out = fx.ok(&["blind", "normalize", "t1"]);
    assert!(
        out.contains("5 questions normalised (5 new sessions, 0 kept)"),
        "{out}"
    );

    let calls = calls_of(&fx, "normalize");
    assert_eq!(calls.len(), 5);
    let sessions: std::collections::BTreeSet<&str> = calls
        .iter()
        .map(|c| c["session"].as_str().unwrap())
        .collect();
    assert_eq!(sessions.len(), 5);
    let root = fx.root.display().to_string();
    for call in &calls {
        let prompt = call["prompt"].as_str().unwrap();
        assert!(prompt.starts_with("# normalize"), "{prompt}");
        assert!(!prompt.contains("For humans"));
        for leak in ["grill-", "control-", "rsdd-1", "rsdd-2", "runs/", &root] {
            assert!(!prompt.contains(leak), "{leak} in {prompt}");
        }
        assert!(!call["cwd"].as_str().unwrap().contains(&root));
    }

    let normalized = json(&fx.task_dir("t1").join("sealed/normalized.json"));
    let questions = normalized["questions"].as_array().unwrap();
    let source_ids: Vec<&str> = questions
        .iter()
        .map(|q| q["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        source_ids,
        ["grill-1", "grill-2", "control-1", "rsdd-1", "rsdd-2"]
    );
    assert_eq!(
        questions[0]["entry"],
        json!({
            "decision": "How long should data be kept?",
            "options": ["one way", "another way"],
            "risk": "the wrong choice hurts users."
        })
    );
    assert_eq!(questions[2]["entry"]["decision"], "Retention period");
    assert_eq!(questions[0]["attempt"], "llm/normalize/001");
    let meta = json(&fx.task_dir("t1").join("llm/normalize/001/meta.json"));
    assert_eq!(meta["state"], "done");
    assert!(meta["input"].as_str().unwrap().starts_with("grill-1#"));

    let out = fx.ok(&["blind", "normalize", "t1"]);
    assert!(out.contains("(0 new sessions, 5 kept)"), "{out}");
    assert_eq!(calls_of(&fx, "normalize").len(), 5);

    fx.ok(&["blind", "normalize", "t1", "--rerun"]);
    assert_eq!(calls_of(&fx, "normalize").len(), 10);
    let normalized = json(&fx.task_dir("t1").join("sealed/normalized.json"));
    assert_eq!(normalized["questions"][0]["attempt"], "llm/normalize/006");
    assert!(
        fx.task_dir("t1")
            .join("llm/normalize/001/output.md")
            .is_file()
    );
}

#[test]
fn rejected_rewrites_are_kept_and_retried_as_new_attempts() {
    let fx = collected();
    fx.respond(
        "normalize.md",
        "**Decision:** keep `src/app.txt`\n**Options:**\n- a\n**Risk:** r\n",
    );
    let err = fx.fails(&["blind", "normalize", "t1"]);
    assert!(
        err.contains("5 of 5 questions were not normalised"),
        "{err}"
    );
    assert!(err.contains("backticks"), "{err}");
    assert!(!err.contains("grill-1"), "{err}");
    assert!(!fx.task_dir("t1").join("sealed/normalized.json").exists());
    let manifest = fx.manifest("t1");
    assert_eq!(manifest["llm"]["normalize"][0]["state"], "rejected");

    fs::remove_file(fx.responses.join("normalize.md")).unwrap();
    let out = fx.ok(&["blind", "normalize", "t1"]);
    assert!(out.contains("(5 new sessions, 0 kept)"), "{out}");
    let normalized = json(&fx.task_dir("t1").join("sealed/normalized.json"));
    assert_eq!(normalized["questions"][4]["attempt"], "llm/normalize/010");
    assert!(
        fx.task_dir("t1")
            .join("llm/normalize/001/output.md")
            .is_file()
    );
}

#[test]
fn group_proposes_merges_under_opaque_ids() {
    let fx = collected();
    let err = fx.fails(&["blind", "group", "t1"]);
    assert!(
        err.contains("run `rsdd-eval blind normalize t1` first"),
        "{err}"
    );
    fx.ok(&["blind", "normalize", "t1"]);
    let out = fx.ok(&["blind", "group", "t1"]);
    assert!(
        out.contains("5 questions in 4 proposed groups, 1 with more than one question"),
        "{out}"
    );

    let calls = calls_of(&fx, "group");
    assert_eq!(calls.len(), 1);
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("# group"), "{prompt}");
    assert!(prompt.contains("After all questions of a task are normalised, propose groups"));
    assert!(!prompt.contains("Rewrite one question"));
    for leak in ["grill-", "control-", "rsdd-1"] {
        assert!(!prompt.contains(leak), "{leak} in {prompt}");
    }

    let proposal_path = fx.task_dir("t1").join("sealed/groups.proposed.json");
    let proposal = json(&proposal_path);
    let editable = read(&proposal_path);
    for leak in ["grill", "control", "rsdd"] {
        assert!(!editable.contains(leak), "{leak} in {editable}");
    }
    assert_eq!(proposal["attempt"], "llm/group/001");
    let groups = proposal["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 4);
    let firsts: Vec<String> = groups
        .iter()
        .map(|g| ids(&g["members"])[0].clone())
        .collect();
    let mut sorted = firsts.clone();
    sorted.sort();
    assert_eq!(firsts, sorted);
    let merged: Vec<&Value> = groups
        .iter()
        .filter(|g| g["members"].as_array().unwrap().len() > 1)
        .collect();
    assert_eq!(merged[0]["name"], "Retention period");
    let texts = proposal["questions"].as_object().unwrap();
    assert_eq!(texts.len(), 5);
    for member in ids(&merged[0]["members"]) {
        assert_eq!(texts[&member]["decision"], "Retention period");
    }

    let mapping = json(&fx.task_dir("t1").join("sealed/opaque-ids.json"));
    assert_eq!(mapping["attempt"], "llm/group/001");
    assert_eq!(mapping["added_alone"].as_array().unwrap().len(), 3);
    let opaque = mapping["ids"].as_object().unwrap();
    assert_eq!(opaque.len(), 5);
    assert!(opaque.keys().all(|k| k.starts_with('q')));
    let mut sources: Vec<&str> = ids(&merged[0]["members"])
        .iter()
        .map(|m| opaque[m].as_str().unwrap())
        .collect();
    sources.sort();
    assert_eq!(sources, ["control-1", "rsdd-1"]);

    let out = fx.ok(&["blind", "group", "t1"]);
    assert!(out.contains("kept"), "{out}");
    assert_eq!(calls_of(&fx, "group").len(), 1);

    let status = fx.ok(&["status", "t1"]);
    assert!(
        status.contains("then rsdd-eval blind publish t1"),
        "{status}"
    );
    assert!(!status.contains("Retention"), "{status}");
}

#[test]
fn group_output_with_unknown_ids_is_rejected() {
    let fx = collected();
    fx.ok(&["blind", "normalize", "t1"]);
    fx.respond(
        "group.md",
        r#"{"groups": [{"name": "x", "ids": ["grill-1", "q01"]}]}"#,
    );
    let err = fx.fails(&["blind", "group", "t1"]);
    assert!(err.contains("unknown id `grill-1`"), "{err}");
    assert!(
        !fx.task_dir("t1")
            .join("sealed/groups.proposed.json")
            .exists()
    );
    fs::remove_file(fx.responses.join("group.md")).unwrap();
    fx.ok(&["blind", "group", "t1"]);
    let proposal = json(&fx.task_dir("t1").join("sealed/groups.proposed.json"));
    assert_eq!(proposal["attempt"], "llm/group/002");
}

#[test]
fn publish_with_the_proposal_writes_a_blind_view_and_a_sealed_key() {
    let fx = collected();
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    let err = fx.fails(&["blind", "publish", "t1"]);
    assert!(err.contains("--accept-proposal"), "{err}");

    let out = fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    assert!(
        out.contains("4 blind questions from 5 source questions"),
        "{out}"
    );

    let dir = fx.task_dir("t1");
    let blind = read(&dir.join("public/blind.md"));
    for leak in ["grill", "control", "rsdd", "runs/", "llm/"] {
        assert!(!blind.contains(leak), "{leak} in {blind}");
    }
    for number in 1..=4 {
        assert!(blind.contains(&format!("\n## {number}\n")), "{blind}");
    }
    assert_eq!(blind.matches("**Decision:**").count(), 4);
    assert_eq!(blind.matches("**Risk:**").count(), 4);
    assert!(
        blind.contains("**Decision:** One wording for 2 questions about Retention period\n"),
        "{blind}"
    );
    assert!(
        !blind.contains("**Decision:** Retention period\n"),
        "{blind}"
    );
    assert!(
        out.contains("merged groups worded (1 new sessions, 0 kept)"),
        "{out}"
    );
    let calls = calls_of(&fx, "merge");
    assert_eq!(calls.len(), 1);
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("# merge"), "{prompt}");
    let list = staged_list(prompt);
    assert!(
        !list.contains("control") && !list.contains("rsdd"),
        "{list}"
    );
    let mode = fs::metadata(dir.join("public/blind.md"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o222, 0);

    let marks = read(&dir.join("public/marks.md"));
    assert!(marks.contains("rater.kind: human"), "{marks}");
    assert!(marks.contains("1:\n2:\n3:\n4:\n"), "{marks}");
    assert!(!marks.contains("important\n"), "{marks}");

    let key = json(&dir.join("sealed/key.json"));
    let entries = key["questions"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    let mut all: Vec<String> = entries.iter().flat_map(|e| ids(&e["sources"])).collect();
    all.sort();
    assert_eq!(all, ["control-1", "grill-1", "grill-2", "rsdd-1", "rsdd-2"]);
    let merged = entries
        .iter()
        .find(|e| e["sources"].as_array().unwrap().len() == 2)
        .unwrap();
    assert_eq!(ids(&merged["sources"]), ["control-1", "rsdd-1"]);

    let meta = json(&dir.join("sealed/blind.json"));
    assert_eq!(meta["groups_from"], "proposal");
    assert_eq!(meta["proposal_attempt"], "llm/group/001");
    assert_eq!(meta["seed"].as_str().unwrap().len(), 16);
    let entry = meta["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["number"] == merged["number"])
        .unwrap();
    assert_eq!(entry["wording"], "group");
    assert_eq!(entry["wording_attempt"], "llm/merge/001");

    let notes = read(&dir.join("sealed/notes.md"));
    assert!(notes.contains("Merged: control-1, rsdd-1."), "{notes}");
    assert!(
        notes.contains("written for the whole group (llm/merge/001)"),
        "{notes}"
    );
    assert!(!notes.contains("saw the grouped question texts"), "{notes}");
    assert!(notes.contains("> ### 1. Retention period"), "{notes}");
    assert!(
        notes.contains("5 source questions became 4 blind questions"),
        "{notes}"
    );

    let manifest = fx.manifest("t1");
    assert_eq!(manifest["blind"]["questions"], 4);
    for name in [
        "public/blind.md",
        "sealed/key.json",
        "sealed/blind.json",
        "sealed/notes.md",
        "sealed/groups.proposed.json",
        "sealed/opaque-ids.json",
    ] {
        assert!(manifest["files"][name].is_string(), "{name}");
    }

    let err = fx.fails(&["blind", "publish", "t1", "--accept-proposal"]);
    assert!(err.contains("already published"), "{err}");
    let err = fx.fails(&["blind", "normalize", "t1"]);
    assert!(err.contains("already published"), "{err}");
    let err = fx.fails(&["blind", "group", "t1", "--rerun"]);
    assert!(err.contains("already published"), "{err}");
    let err = fx.fails(&["collect", "t1", "control"]);
    assert!(err.contains("are published"), "{err}");

    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("blind: 4 questions published"), "{status}");
    assert!(status.contains("marks: 0 of 4"), "{status}");
    assert!(status.contains("next: rsdd-eval mark t1"), "{status}");
}

fn staged_list(prompt: &str) -> String {
    let line = prompt
        .lines()
        .find(|l| l.starts_with("Questions: `"))
        .unwrap();
    read(std::path::Path::new(
        line.trim_start_matches("Questions: `")
            .trim_end_matches('`'),
    ))
}

fn opaque_of(fx: &Fixture) -> std::collections::BTreeMap<String, String> {
    let mapping = json(&fx.task_dir("t1").join("sealed/opaque-ids.json"));
    mapping["ids"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (v.as_str().unwrap().to_string(), k.clone()))
        .collect()
}

#[test]
fn publish_uses_the_human_groups_file() {
    let fx = collected();
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    let groups = fx.task_dir("t1").join("sealed/groups.json");
    let q = opaque_of(&fx);

    write(
        &groups,
        &json!({"attempt": "llm/group/001", "groups": [
            {"name": "Retention", "members": ["grill-1", "control-1"]}
        ]})
        .to_string(),
    );
    let err = fx.fails(&["blind", "publish", "t1"]);
    assert!(err.contains("unknown question `grill-1`"), "{err}");

    write(
        &groups,
        &json!({"attempt": "llm/group/001", "groups": [
            {"name": "Retention", "members": [q["grill-1"], q["control-1"]]}
        ]})
        .to_string(),
    );
    let err = fx.fails(&["blind", "publish", "t1"]);
    let mut missing = [
        q["grill-2"].clone(),
        q["rsdd-1"].clone(),
        q["rsdd-2"].clone(),
    ];
    missing.sort();
    assert!(
        err.contains(&format!("missing: {}", missing.join(", "))),
        "{err}"
    );

    write(
        &groups,
        &json!({"attempt": "llm/group/001", "groups": [
            {"name": "Retention", "members": [q["rsdd-1"], q["grill-1"], q["control-1"]],
             "representative": q["grill-1"]},
            {"name": "Archive", "members": [q["grill-2"]]},
            {"name": "Purge", "members": [q["rsdd-2"]]}
        ]})
        .to_string(),
    );
    let err = fx.fails(&["blind", "publish", "t1"]);
    assert!(err.contains("unknown field `representative`"), "{err}");

    let good = json!({"attempt": "llm/group/001", "groups": [
        {"name": "Retention", "members": [q["rsdd-1"], q["grill-1"], q["control-1"]]},
        {"name": "Archive", "members": [q["grill-2"]]},
        {"name": "Purge", "members": [q["rsdd-2"]]}
    ]});
    write(&groups, &good.to_string());
    let err = fx.fails(&["blind", "publish", "t1", "--accept-proposal"]);
    assert!(err.contains("drop --accept-proposal"), "{err}");
    let out = fx.ok(&["blind", "publish", "t1"]);
    assert!(
        out.contains("3 blind questions from 5 source questions"),
        "{out}"
    );
    assert!(out.contains("human's groups.json"), "{out}");

    let dir = fx.task_dir("t1");
    let blind = read(&dir.join("public/blind.md"));
    assert!(
        blind.contains("**Decision:** One wording for 3 questions about"),
        "{blind}"
    );
    for member in ["How long should data be kept?", "Retention period"] {
        let line = format!("**Decision:** {member}\n");
        assert!(!blind.contains(&line), "{blind}");
    }
    let meta = json(&dir.join("sealed/blind.json"));
    assert_eq!(meta["groups_from"], "human");
    assert_eq!(meta["proposal_attempt"], "llm/group/001");
    let entry = meta["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["group"] == "Retention")
        .unwrap();
    assert_eq!(ids(&entry["members"]), ["grill-1", "control-1", "rsdd-1"]);
    assert_eq!(entry["wording"], "group");
    let single = meta["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["group"] == "Archive")
        .unwrap();
    assert_eq!(single["wording"], "only member");
    assert!(single["wording_attempt"].is_null());
    let notes = read(&dir.join("sealed/notes.md"));
    assert!(notes.contains("saw the grouped question texts"), "{notes}");
    let mode = fs::metadata(&groups).unwrap().permissions().mode();
    assert_eq!(mode & 0o222, 0);
    let manifest = fx.manifest("t1");
    assert!(manifest["files"]["sealed/groups.json"].is_string());
    assert!(manifest["files"]["sealed/opaque-ids.json"].is_string());
}

#[test]
fn publish_refuses_a_groups_file_from_another_proposal() {
    let fx = collected();
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    let dir = fx.task_dir("t1");
    fs::copy(
        dir.join("sealed/groups.proposed.json"),
        dir.join("sealed/groups.json"),
    )
    .unwrap();
    fx.ok(&["blind", "group", "t1", "--rerun"]);
    let err = fx.fails(&["blind", "publish", "t1"]);
    assert!(
        err.contains("is not based on the current proposal (llm/group/002)"),
        "{err}"
    );
    fs::copy(
        dir.join("sealed/groups.proposed.json"),
        dir.join("sealed/groups.json"),
    )
    .unwrap();
    fx.ok(&["blind", "publish", "t1"]);
}

#[test]
fn rejected_group_wordings_block_publish_and_are_retried() {
    let fx = collected();
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    fx.respond("merge.md", "**Decision:** d\n**Options:**\n- a\n");
    let err = fx.fails(&["blind", "publish", "t1", "--accept-proposal"]);
    assert!(err.contains("1 merged groups got no wording"), "{err}");
    assert!(err.contains("no **Risk:**"), "{err}");
    assert!(!err.contains("control-1"), "{err}");
    let dir = fx.task_dir("t1");
    assert!(!dir.join("public/blind.md").exists());
    assert!(fx.manifest("t1")["blind"].is_null());

    fs::remove_file(fx.responses.join("merge.md")).unwrap();
    let out = fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    assert!(out.contains("(1 new sessions, 0 kept)"), "{out}");
    let meta = json(&dir.join("sealed/blind.json"));
    let merged = meta["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["wording"] == "group")
        .unwrap();
    assert_eq!(merged["wording_attempt"], "llm/merge/002");
    assert!(dir.join("llm/merge/001/output.md").is_file());
}
