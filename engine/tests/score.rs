mod common;

use std::fs;

use serde_json::{Value, json};

use common::{Fixture, git, json, read, write};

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

const REFERENCE: &str = "# My list\n\n1. Retention period for stored data\n2. Who may purge data\n3. Whether purges are logged\n";

fn number_of(fx: &Fixture, source: &str) -> usize {
    let key = json(&fx.task_dir("t1").join("sealed/key.json"));
    key["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["sources"].as_array().unwrap().iter().any(|s| s == source))
        .map(|q| q["number"].as_u64().unwrap() as usize)
        .unwrap()
}

fn locked() -> Fixture {
    let fx = Fixture::new();
    write(&fx.inputs.join("reference.md"), REFERENCE);
    fx.respond("grill.turns.json", TURNS);
    fx.respond("extract.md", EXTRACT);
    fx.respond("control.md", CONTROL);
    fx.respond(
        "coder.files.json",
        r#"{"src/app.txt": "v3\npurge: anyone\n"}"#,
    );
    fx.ok(&["freeze"]);
    fx.init("t1", "HEAD");
    for variant in ["grill", "rsdd", "control"] {
        fx.ok(&["run", "t1", variant]);
        fx.ok(&["collect", "t1", variant]);
    }
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    let key = json(&fx.task_dir("t1").join("sealed/key.json"));
    let mut marks = String::from("# Marks, task t1\n\nrater.kind: human\n\n");
    for entry in key["questions"].as_array().unwrap() {
        let rsdd = entry["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s.as_str().unwrap().starts_with("rsdd-"));
        marks.push_str(&format!(
            "{}: {}\n",
            entry["number"],
            if rsdd { "important" } else { "not important" }
        ));
    }
    fs::write(fx.task_dir("t1").join("public/marks.md"), marks).unwrap();
    fx.ok(&["mark", "t1", "--lock", "--no-wait"]);
    fx
}

fn respond_matches(fx: &Fixture) {
    let shared = number_of(fx, "control-1");
    let purge = number_of(fx, "rsdd-2");
    let grill = number_of(fx, "grill-1");
    fx.respond(
        "match.md",
        &json!({"matches": [
            {"item": 1, "question": shared, "type": "partial", "reading": "strict", "reason": "both ask how long data is kept"},
            {"item": 2, "question": purge, "type": "full", "reading": "lenient", "reason": "who may purge"},
            {"item": 1, "question": grill, "type": "full", "reading": "lenient", "reason": "retention | period"}
        ]})
        .to_string(),
    );
}

fn calls_of(fx: &Fixture, role: &str) -> Vec<Value> {
    fx.calls()
        .into_iter()
        .filter(|c| c["role"] == role)
        .collect()
}

const PRIMARY: &str = "| Variant | Asked | Important | Share important |\n| --- | ---: | ---: | ---: |\n| grill-me | 2 | 0 | 0% |\n| control | 1 | 1 | 100% |\n| RSDD | 2 | 2 | 100% |\n";

#[test]
fn match_silent_and_report_refuse_until_their_inputs_exist() {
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
    fx.ok(&["blind", "normalize", "t1"]);
    fx.ok(&["blind", "group", "t1"]);
    fx.ok(&["blind", "publish", "t1", "--accept-proposal"]);
    for args in [
        vec!["match", "t1"],
        vec!["silent", "t1", "--accept-proposal"],
        vec!["report", "t1", "--accept-proposals"],
    ] {
        let err = fx.fails(&args);
        assert!(err.contains("marks of task t1 are not locked"), "{err}");
    }
    assert!(calls_of(&fx, "match").is_empty());
    let err = fx.fails(&["clean", "t1"]);
    assert!(err.contains("no report yet"), "{err}");
}

#[test]
fn match_proposes_pairs_without_showing_the_variants() {
    let fx = locked();
    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("next: rsdd-eval match t1"), "{status}");
    respond_matches(&fx);
    let out = fx.ok(&["match", "t1"]);
    assert!(
        out.contains("3 proposed matches, 1 under the strict reading (llm/match/001)"),
        "{out}"
    );
    let calls = calls_of(&fx, "match");
    assert_eq!(calls.len(), 1);
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("# match"), "{prompt}");
    let questions_path = prompt
        .lines()
        .find_map(|l| l.strip_prefix("Questions: `"))
        .unwrap()
        .trim_end_matches('`');
    let root = fx.root.display().to_string();
    assert!(!questions_path.contains(&root));

    let proposal_path = fx.task_dir("t1").join("scoring/matching.proposed.json");
    let proposal = json(&proposal_path);
    assert_eq!(proposal["attempt"], "llm/match/001");
    assert_eq!(proposal["items"].as_array().unwrap().len(), 3);
    assert_eq!(proposal["items"][1]["text"], "Who may purge data");
    assert_eq!(proposal["matches"].as_array().unwrap().len(), 3);
    let text = read(&proposal_path);
    for leak in ["grill", "control-", "rsdd-"] {
        assert!(!text.contains(leak), "{leak} in {text}");
    }

    let out = fx.ok(&["match", "t1"]);
    assert!(out.contains("(llm/match/001, kept)"), "{out}");
    assert_eq!(calls_of(&fx, "match").len(), 1);
    fx.ok(&["match", "t1", "--rerun"]);
    assert_eq!(calls_of(&fx, "match").len(), 2);
    assert_eq!(json(&proposal_path)["attempt"], "llm/match/002");

    fx.respond(
        "match.md",
        r#"{"matches": [{"item": 9, "question": 1, "type": "full", "reading": "strict", "reason": "r"}]}"#,
    );
    let err = fx.fails(&["match", "t1", "--rerun"]);
    assert!(err.contains("item 9"), "{err}");
    assert_eq!(fx.manifest("t1")["llm"]["match"][2]["state"], "rejected");
}

#[test]
fn silent_reads_the_items_rsdd_left_uncovered_in_its_worktree() {
    let fx = locked();
    respond_matches(&fx);
    fx.ok(&["match", "t1"]);
    let err = fx.fails(&["silent", "t1"]);
    assert!(
        err.contains("scoring/matching.json does not exist"),
        "{err}"
    );
    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 2, "verdict": "decided silently", "explanation": "anyone may purge", "evidence": [{"path": "src/app.txt", "line": 2}]},
          {"item": 3, "verdict": "not decided", "explanation": "no logging is touched", "evidence": []}
        ]}"#,
    );
    let out = fx.ok(&["silent", "t1", "--accept-proposal"]);
    assert!(
        out.contains("verdicts for 2 reference items RSDD did not cover (llm/silent/001"),
        "{out}"
    );
    assert!(out.contains("with the rsdd worktree"), "{out}");

    let calls = calls_of(&fx, "silent");
    assert_eq!(calls.len(), 1);
    let worktree = fx.worktree("t1", "rsdd").display().to_string();
    assert_eq!(calls[0]["cwd"], worktree.as_str());
    let prompt = calls[0]["prompt"].as_str().unwrap();
    assert!(
        prompt.contains(&format!("Repository: {worktree}")),
        "{prompt}"
    );
    let items_path = prompt
        .lines()
        .find_map(|l| l.strip_prefix("Items: `"))
        .unwrap()
        .trim_end_matches('`');
    let items: Value = serde_json::from_str(&read(std::path::Path::new(items_path))).unwrap();
    assert_eq!(
        items,
        json!([{"item": 2, "text": "Who may purge data"}, {"item": 3, "text": "Whether purges are logged"}])
    );
    let meta = json(&fx.task_dir("t1").join("llm/silent/001/meta.json"));
    let deny: Vec<&str> = meta["deny"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
    assert!(!deny.contains(&worktree.as_str()), "{deny:?}");
    assert!(
        deny.contains(&fx.root.display().to_string().as_str()),
        "{deny:?}"
    );
    assert!(
        deny.contains(&fx.worktree("t1", "grill").display().to_string().as_str()),
        "{deny:?}"
    );

    let proposal = json(&fx.task_dir("t1").join("scoring/silent.proposed.json"));
    assert_eq!(proposal["matching_file"], "scoring/matching.proposed.json");
    assert_eq!(proposal["items"][0]["verdict"], "decided silently");
    assert_eq!(proposal["items"][1]["text"], "Whether purges are logged");
    let snapshot = json(&fx.task_dir("t1").join("scoring/rsdd-files.json"));
    assert_eq!(snapshot["files"]["src/app.txt"], 2);

    fx.respond(
        "silent.md",
        r#"{"items": [{"item": 2, "verdict": "partly", "explanation": "x"}, {"item": 3, "verdict": "not decided", "explanation": "x"}]}"#,
    );
    let err = fx.fails(&["silent", "t1", "--accept-proposal", "--rerun"]);
    assert!(err.contains("cites no"), "{err}");
}

#[test]
fn report_scores_the_marks_and_is_reproducible() {
    let fx = locked();
    respond_matches(&fx);
    fx.ok(&["match", "t1"]);
    fx.respond(
        "silent.md",
        r#"{"items": [
          {"item": 2, "verdict": "decided silently", "explanation": "Anyone may purge.", "evidence": [{"path": "src/app.txt", "line": 2}, {"path": "src/other.txt", "line": 1}]},
          {"item": 3, "verdict": "not decided", "explanation": "No logging is touched."}
        ]}"#,
    );
    fx.ok(&["silent", "t1", "--accept-proposal"]);
    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("rsdd-eval report t1"), "{status}");
    let err = fx.fails(&["report", "t1"]);
    assert!(
        err.contains("scoring/matching.json does not exist"),
        "{err}"
    );

    let out = fx.ok(&["report", "t1", "--accept-proposals"]);
    assert!(
        out.contains("t1 RSDD: asked 2, important 2, share 100%"),
        "{out}"
    );
    let dir = fx.task_dir("t1");
    let report = read(&dir.join("scoring/report.md"));
    assert!(report.contains(PRIMARY), "{report}");
    assert!(
        report.contains("5 source questions became 4 blind questions"),
        "{report}"
    );
    assert!(
        report.contains("| Variant | Items covered (of 3) | Important questions not on the list |\n| --- | ---: | ---: |\n| grill-me | 0 | 0 |\n| control | 1 | 0 |\n| RSDD | 1 | 1 |\n"),
        "{report}"
    );
    assert!(
        report.contains("All strict matches were partial."),
        "{report}"
    );
    assert!(report.contains("retention \\| period"), "{report}");
    assert!(
        report.contains("grill-me's coverage changes from 0 to 1; RSDD's coverage changes from 1 to 2; RSDD's \"not on the list\" count drops from 1 to 0"),
        "{report}"
    );
    assert!(
        report.contains("was asked by control and RSDD and counts for both"),
        "{report}"
    );
    assert!(
        report.contains("- **Item 2, Who may purge data.** Decided silently. Anyone may purge. Evidence: `src/app.txt:2` (a changed line in rsdd.diff), `src/other.txt:1` (check failed: the file is not in rsdd.diff). The reviewer did not ask."),
        "{report}"
    );
    assert!(
        report.contains("2 of the 3 reference items were not asked about by any variant"),
        "{report}"
    );
    assert!(
        report.contains("The reference-list matching is the LLM proposal"),
        "{report}"
    );
    assert!(report.contains("accepted unreviewed"), "{report}");
    assert!(report.contains("`--no-wait`"), "{report}");
    assert!(report.contains("`llm/normalize/` (5 attempts)"), "{report}");
    assert!(report.contains("`sealed/key.json`"), "{report}");

    let scoring = json(&dir.join("scoring/scoring.json"));
    assert_eq!(
        scoring["primary"][0],
        json!({"variant": "grill", "asked": 2, "important": 0, "share_percent": 0})
    );
    assert_eq!(scoring["secondary"][2]["strict_items"], json!([1]));
    assert_eq!(scoring["secondary"][2]["lenient_items"], json!([1, 2]));
    assert_eq!(scoring["rsdd_found_missed_by_grill"], 2);
    assert_eq!(scoring["matching_from"], "proposal");
    assert_eq!(scoring["silent"][0]["evidence"][1]["check"], "not-in-diff");

    let before = (
        read(&dir.join("scoring/report.md")),
        read(&dir.join("scoring/scoring.json")),
    );
    fx.ok(&["report", "t1", "--accept-proposals"]);
    let after = (
        read(&dir.join("scoring/report.md")),
        read(&dir.join("scoring/scoring.json")),
    );
    assert_eq!(before, after);

    write(
        &dir.join("scoring/threats.md"),
        "# Extra\n\n- The reviewer prompt was tuned on two earlier tasks.\n",
    );
    fx.ok(&["report", "t1", "--accept-proposals"]);
    let report = read(&dir.join("scoring/report.md"));
    assert!(
        report.contains("- The reviewer prompt was tuned on two earlier tasks.\n"),
        "{report}"
    );
    assert!(report.contains("`scoring/threats.md`"), "{report}");
    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("rsdd-eval clean t1"), "{status}");
}

#[test]
fn corrected_matching_requires_a_new_silent_analysis() {
    let fx = locked();
    respond_matches(&fx);
    fx.ok(&["match", "t1"]);
    fx.ok(&["silent", "t1", "--accept-proposal"]);
    let dir = fx.task_dir("t1");
    let mut matching = json(&dir.join("scoring/matching.proposed.json"));
    for m in matching["matches"].as_array_mut().unwrap() {
        if m["item"] == 2 {
            m["reading"] = json!("strict");
            m["reason"] = json!("corrected by the human");
        }
    }
    fs::write(
        dir.join("scoring/matching.json"),
        serde_json::to_string_pretty(&matching).unwrap(),
    )
    .unwrap();
    let err = fx.fails(&["report", "t1", "--accept-proposals"]);
    assert!(err.contains("RSDD did not cover items [3]"), "{err}");
    assert!(err.contains("rsdd-eval silent t1"), "{err}");

    fx.ok(&["silent", "t1"]);
    let proposal = json(&dir.join("scoring/silent.proposed.json"));
    assert_eq!(proposal["matching_file"], "scoring/matching.json");
    assert_eq!(proposal["items"].as_array().unwrap().len(), 1);
    fs::copy(
        dir.join("scoring/silent.proposed.json"),
        dir.join("scoring/silent.json"),
    )
    .unwrap();
    fx.ok(&["report", "t1"]);
    let scoring = json(&dir.join("scoring/scoring.json"));
    assert_eq!(scoring["matching_from"], "human");
    assert_eq!(scoring["silent_from"], "human");
    assert_eq!(scoring["secondary"][2]["strict_items"], json!([1, 2]));
    let report = read(&dir.join("scoring/report.md"));
    assert!(report.contains("corrected by the human"), "{report}");
    assert!(!report.contains("LLM proposal, accepted"), "{report}");

    let mut bad = matching.clone();
    bad["matches"][0]["question"] = json!(99);
    fs::write(
        dir.join("scoring/matching.json"),
        serde_json::to_string_pretty(&bad).unwrap(),
    )
    .unwrap();
    let err = fx.fails(&["report", "t1"]);
    assert!(err.contains("blind question 99"), "{err}");
}

#[test]
fn report_refuses_changed_marks() {
    let fx = locked();
    respond_matches(&fx);
    fx.ok(&["match", "t1"]);
    fx.ok(&["silent", "t1", "--accept-proposal"]);
    let marks = fx.task_dir("t1").join("public/marks.md");
    let mut perms = fs::metadata(&marks).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o644);
    fs::set_permissions(&marks, perms).unwrap();
    let text = read(&marks).replace("not important", "important");
    fs::write(&marks, text).unwrap();
    let err = fx.fails(&["report", "t1", "--accept-proposals"]);
    assert!(err.contains("public/marks.md changed"), "{err}");
}

#[test]
fn clean_removes_worktrees_and_staging_and_aggregate_summarises() {
    let fx = locked();
    respond_matches(&fx);
    fx.ok(&["match", "t1"]);
    fx.ok(&["silent", "t1", "--accept-proposal"]);
    fx.ok(&["report", "t1", "--accept-proposals"]);

    let out = fx.ok(&["aggregate"]);
    assert!(out.contains("1 tasks summarised"), "{out}");
    let summary = read(&fx.root.join("summary.md"));
    assert!(
        summary.contains("| 1 | RSDD | 2 | 2 | 100% | 1 of 3 |"),
        "{summary}"
    );
    assert!(
        summary.contains("| control | 1 | 1 | 100% | 100% | 1 of 3 |"),
        "{summary}"
    );
    assert!(summary.contains("**Precision**"), "{summary}");
    assert!(
        summary.contains("Value: 1.00 over 1 task. State: **open**"),
        "{summary}"
    );
    assert!(!summary.contains("State: **met**"), "{summary}");
    assert!(
        summary.contains("1 of 1 task. State: **open**"),
        "{summary}"
    );
    let data = json(&fx.root.join("summary.json"));
    assert_eq!(data["totals"][2]["mean_share"], 1.0);
    assert_eq!(data["criteria"][0]["state"], "open");
    assert_eq!(data["criteria"][1]["state"], "open");
    for leak in ["Add retention", "Who may purge"] {
        assert!(!summary.contains(leak), "{leak} in {summary}");
    }
    let err = fx.fails(&["aggregate", "t2"]);
    assert!(err.contains("task t2 does not exist"), "{err}");

    for variant in ["grill", "control", "rsdd"] {
        assert!(fx.worktree("t1", variant).is_dir());
    }
    let out = fx.ok(&["clean", "t1"]);
    assert!(out.contains("removed 4 paths"), "{out}");
    for variant in ["grill", "control", "rsdd"] {
        assert!(!fx.worktree("t1", variant).exists());
    }
    assert!(!fx.cache.join("rsdd-eval/staging/t1").exists());
    let worktrees = git(&fx.repo, &["worktree", "list"]);
    assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
    assert!(fx.manifest("t1")["cleaned"]["cleaned_at"].is_string());

    let before = read(&fx.task_dir("t1").join("scoring/scoring.json"));
    fx.ok(&["report", "t1", "--accept-proposals"]);
    assert_eq!(
        before,
        read(&fx.task_dir("t1").join("scoring/scoring.json"))
    );
    let status = fx.ok(&["status", "t1"]);
    assert!(status.contains("cleaned at"), "{status}");
}
