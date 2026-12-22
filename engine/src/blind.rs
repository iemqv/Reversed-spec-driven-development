use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::collect::{QuestionsFile, json_object};
use crate::config::{Config, Layout};
use crate::freeze::{self, Freeze};
use crate::llm::{self, LlmAttempt, LlmState, StepRequest};
use crate::task::{Manifest, QUESTIONS, TASK_TEXT, VARIANTS};
use crate::util::{
    SeededRng, new_seed, now, read_json, seed_text, sha256_bytes, sha256_file, write_json,
    write_raw,
};
use crate::variant::{OpenAgent, brief_body, open_agent, path_text, render};

pub const NORMALIZE_STEP: &str = "normalize";
pub const NORMALIZE_PROMPT: &str = "eval/prompts/normalize.md";
pub const GROUP_STEP: &str = "group";
pub const GROUP_PROMPT: &str = "eval/prompts/group.md";
pub const MERGE_STEP: &str = "merge";
pub const MERGE_PROMPT: &str = "eval/prompts/merge.md";
pub const NORMALIZER_BRIEF: &str = "eval/normalizer-brief.md";

pub const NORMALIZED: &str = "sealed/normalized.json";
pub const PROPOSED: &str = "sealed/groups.proposed.json";
pub const OPAQUE_IDS: &str = "sealed/opaque-ids.json";
pub const GROUPS: &str = "sealed/groups.json";
pub const KEY: &str = "sealed/key.json";
pub const BLIND_META: &str = "sealed/blind.json";
pub const NOTES: &str = "sealed/notes.md";
pub const BLIND: &str = "public/blind.md";
pub const MARKS: &str = "public/marks.md";

pub const RATER_KIND: &str = "human";

const GROUPING_START: &str = "After all questions";
const TASK_INPUT: &str = "task.md";
const QUESTION_INPUT: &str = "question.md";
const LIST_INPUT: &str = "list.json";
const GROUP_WORDING: &str = "group";
const MEMBER_WORDING: &str = "only member";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindRecord {
    pub published_at: String,
    pub questions: usize,
    pub groups_from: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlindEntry {
    pub decision: String,
    pub options: Vec<String>,
    pub risk: String,
}

impl BlindEntry {
    pub fn render(&self) -> String {
        let mut text = format!("**Decision:** {}\n**Options:**\n", self.decision);
        for option in &self.options {
            text.push_str(&format!("- {option}\n"));
        }
        text.push_str(&format!("**Risk:** {}\n", self.risk));
        text
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedFile {
    pub schema: u32,
    pub task: String,
    pub questions: Vec<NormalizedQuestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedQuestion {
    pub id: String,
    pub variant: String,
    pub input: String,
    pub attempt: String,
    pub original: String,
    pub entry: BlindEntry,
}

// Unknown fields are refused so that a `representative` left in an edited
// groups file fails loudly: merged groups are shown in a wording written for
// the whole group, never one member's (DECISIONS.md, decision 16).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GroupsFile {
    pub attempt: Option<String>,
    pub groups: Vec<Group>,
}

// The proposal is the file the human copies and edits, so it holds opaque ids
// and neutral texts only. The opaque id -> source id mapping, which names the
// variants, lives in `OPAQUE_IDS` (DECISIONS.md, decision 15).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proposal {
    pub schema: u32,
    pub task: String,
    pub attempt: String,
    pub questions: BTreeMap<String, BlindEntry>,
    pub groups: Vec<Group>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpaqueIds {
    pub schema: u32,
    pub task: String,
    pub attempt: String,
    pub seed: String,
    pub normalized_sha256: String,
    pub ids: BTreeMap<String, String>,
    pub added_alone: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyFile {
    pub schema: u32,
    pub task: String,
    pub questions: Vec<KeyEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyEntry {
    pub number: usize,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindMeta {
    pub schema: u32,
    pub task: String,
    pub seed: String,
    pub published_at: String,
    pub groups_from: String,
    pub groups_file: String,
    pub groups_sha256: String,
    pub opaque_ids_sha256: String,
    pub proposal_attempt: String,
    pub normalized_sha256: String,
    pub entries: Vec<BlindMetaEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlindMetaEntry {
    pub number: usize,
    pub group: String,
    pub members: Vec<String>,
    pub wording: String,
    pub wording_attempt: Option<String>,
}

pub struct StepOptions<'a> {
    pub task: &'a str,
    pub agent: Option<&'a str>,
    pub rerun: bool,
}

pub struct NormalizeSummary {
    pub total: usize,
    pub reused: usize,
    pub ran: usize,
}

pub struct GroupSummary {
    pub attempt: String,
    pub reused: bool,
    pub questions: usize,
    pub groups: usize,
    pub merged: usize,
}

pub struct PublishSummary {
    pub questions: usize,
    pub sources: usize,
    pub groups_from: String,
    pub merge_ran: usize,
    pub merge_reused: usize,
}

struct SourceQuestion {
    id: String,
    variant: String,
    text: String,
    input: String,
}

pub fn is_published(manifest: &Manifest) -> bool {
    manifest.blind.is_some()
}

fn refuse_published(manifest: &Manifest) -> Result<()> {
    if is_published(manifest) {
        bail!(
            "the blind questions of task {} are already published; blinding cannot change after the human has seen them",
            manifest.id
        );
    }
    Ok(())
}

fn source_questions(layout: &Layout, manifest: &Manifest) -> Result<Vec<SourceQuestion>> {
    let mut sources = Vec::new();
    for variant in VARIANTS {
        if !manifest.is_collected(layout, variant) {
            bail!(
                "variant {variant} of task {} is not collected; run and collect all three variants first",
                manifest.id
            );
        }
        let record = manifest.current_run(variant).expect("collected run");
        let file: QuestionsFile = read_json(
            &layout
                .task_dir(&manifest.id)
                .join(&record.dir)
                .join(QUESTIONS),
        )?;
        for question in file.questions {
            let hash = sha256_bytes(question.text.as_bytes());
            sources.push(SourceQuestion {
                input: format!("{}#{}", question.id, &hash[..16]),
                id: question.id,
                variant: variant.to_string(),
                text: question.text,
            });
        }
    }
    Ok(sources)
}

pub fn parse_entry(output: &str) -> std::result::Result<BlindEntry, String> {
    #[derive(PartialEq)]
    enum Part {
        Before,
        Decision,
        Options,
        Risk,
    }
    let mut part = Part::Before;
    let mut decision = Vec::new();
    let mut options: Vec<String> = Vec::new();
    let mut risk = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("**Decision:**") {
            if part != Part::Before {
                return Err("the output has more than one **Decision:** line".to_string());
            }
            part = Part::Decision;
            decision.push(rest.trim().to_string());
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("**Options:**") {
            if part != Part::Decision {
                return Err("**Options:** must follow **Decision:** and appear once".to_string());
            }
            if !rest.trim().is_empty() {
                return Err(
                    "the options must be listed below **Options:**, one per line".to_string(),
                );
            }
            part = Part::Options;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("**Risk:**") {
            if part != Part::Options {
                return Err("**Risk:** must follow **Options:** and appear once".to_string());
            }
            part = Part::Risk;
            risk.push(rest.trim().to_string());
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        match part {
            Part::Before => {}
            Part::Decision => decision.push(trimmed.to_string()),
            Part::Options => {
                if let Some(option) = trimmed
                    .strip_prefix("- ")
                    .or_else(|| trimmed.strip_prefix("* "))
                {
                    options.push(option.trim().to_string());
                } else if let Some(last) = options.last_mut() {
                    last.push(' ');
                    last.push_str(trimmed);
                } else {
                    return Err(format!("unexpected text under **Options:**: `{trimmed}`"));
                }
            }
            Part::Risk => risk.push(trimmed.to_string()),
        }
    }
    let join = |parts: Vec<String>| {
        parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let entry = BlindEntry {
        decision: join(decision),
        options: options.into_iter().filter(|o| !o.is_empty()).collect(),
        risk: join(risk),
    };
    if entry.decision.is_empty() {
        return Err("the output has no **Decision:**".to_string());
    }
    if entry.options.is_empty() {
        return Err("the output lists no options under **Options:**".to_string());
    }
    if entry.risk.is_empty() {
        return Err("the output has no **Risk:**".to_string());
    }
    if entry.render().contains('`') {
        return Err("the output contains backticks, a trace of code references".to_string());
    }
    Ok(entry)
}

fn stored_output(layout: &Layout, manifest: &Manifest, attempt: &LlmAttempt) -> Result<String> {
    let output = format!("{}/{}", attempt.dir, llm::OUTPUT_FILE);
    manifest.verify_files(layout, &[&output])?;
    fs::read_to_string(layout.task_dir(&manifest.id).join(&output))
        .with_context(|| format!("cannot read {output}"))
}

fn lazy_agent<'a>(
    slot: &'a mut Option<OpenAgent>,
    config: &Config,
    freeze: &Freeze,
    requested: Option<&str>,
) -> Result<&'a OpenAgent> {
    if slot.is_none() {
        *slot = Some(open_agent(config, freeze, requested)?);
    }
    Ok(slot.as_ref().expect("agent"))
}

pub fn normalize(layout: &Layout, config: &Config, opts: StepOptions) -> Result<NormalizeSummary> {
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    refuse_published(&manifest)?;
    manifest.verify_files(layout, &[TASK_TEXT])?;
    let sources = source_questions(layout, &manifest)?;
    if sources.is_empty() {
        bail!(
            "no variant of task {} asked a question; there is nothing to blind",
            manifest.id
        );
    }
    let task_text = fs::read(layout.task_dir(&manifest.id).join(TASK_TEXT))?;
    let template = freeze.read_frozen(NORMALIZE_PROMPT)?;
    let mut agent = None;
    let mut questions = Vec::new();
    let mut failures = Vec::new();
    let (mut reused, mut ran) = (0, 0);
    for source in &sources {
        let previous = llm::latest(&manifest, NORMALIZE_STEP, &source.input).cloned();
        if let Some(attempt) = previous.filter(|a| a.state == LlmState::Done && !opts.rerun) {
            let text = stored_output(layout, &manifest, &attempt)?;
            let entry = parse_entry(&text).map_err(|e| {
                anyhow::anyhow!("the stored output of {} is not valid: {e}", attempt.dir)
            })?;
            questions.push(normalized(source, &attempt, entry));
            reused += 1;
            continue;
        }
        let agent = lazy_agent(&mut agent, config, &freeze, opts.agent)?;
        let (attempt, result) = llm::run_step(
            layout,
            &freeze,
            agent,
            &mut manifest,
            StepRequest {
                step: NORMALIZE_STEP,
                input: &source.input,
                staged: vec![
                    (TASK_INPUT.to_string(), task_text.clone()),
                    (QUESTION_INPUT.to_string(), source.text.clone().into_bytes()),
                ],
                workdir: None,
                own_worktree: None,
            },
            |inputs| {
                render(
                    brief_body(&template),
                    &[
                        ("TASK_FILE", &path_text(&inputs.join(TASK_INPUT))),
                        ("QUESTION_FILE", &path_text(&inputs.join(QUESTION_INPUT))),
                    ],
                )
            },
            parse_entry,
        )?;
        ran += 1;
        match result {
            Ok(entry) => questions.push(normalized(source, &attempt, entry)),
            Err(reason) => failures.push(format!(
                "{} was {}: {reason}",
                attempt.dir,
                attempt.state.describe()
            )),
        }
    }
    if !failures.is_empty() {
        bail!(
            "{} of {} questions were not normalised:\n  {}\nrun `rsdd-eval blind normalize {}` again to retry them as new attempts; finished ones are kept",
            failures.len(),
            sources.len(),
            failures.join("\n  "),
            manifest.id
        );
    }
    write_json(
        &layout.task_dir(&manifest.id).join(NORMALIZED),
        &NormalizedFile {
            schema: 1,
            task: manifest.id.clone(),
            questions,
        },
    )?;
    Ok(NormalizeSummary {
        total: sources.len(),
        reused,
        ran,
    })
}

fn normalized(
    source: &SourceQuestion,
    attempt: &LlmAttempt,
    entry: BlindEntry,
) -> NormalizedQuestion {
    NormalizedQuestion {
        id: source.id.clone(),
        variant: source.variant.clone(),
        input: source.input.clone(),
        attempt: attempt.dir.clone(),
        original: source.text.clone(),
        entry,
    }
}

fn load_normalized(layout: &Layout, manifest: &Manifest) -> Result<(NormalizedFile, String)> {
    let path = layout.task_dir(&manifest.id).join(NORMALIZED);
    if !path.is_file() {
        bail!(
            "{NORMALIZED} does not exist; run `rsdd-eval blind normalize {}` first",
            manifest.id
        );
    }
    let file: NormalizedFile = read_json(&path)?;
    let sources = source_questions(layout, manifest)?;
    let expected: Vec<&str> = sources.iter().map(|s| s.input.as_str()).collect();
    let found: Vec<&str> = file.questions.iter().map(|q| q.input.as_str()).collect();
    if expected != found {
        bail!(
            "{NORMALIZED} does not match the collected questions; run `rsdd-eval blind normalize {}` again",
            manifest.id
        );
    }
    Ok((file, sha256_file(&path)?))
}

pub fn grouping_rules(brief: &str) -> Result<String> {
    let body = brief_body(brief);
    let start = body
        .lines()
        .scan(0, |offset, line| {
            let at = *offset;
            *offset += line.len() + 1;
            Some((at, line))
        })
        .find(|(_, line)| line.trim_start().starts_with(GROUPING_START))
        .map(|(at, _)| at)
        .with_context(|| {
            format!("{NORMALIZER_BRIEF} has no grouping instructions (a paragraph starting `{GROUPING_START}`)")
        })?;
    Ok(body[start..].trim().to_string())
}

#[derive(Serialize)]
struct ListItem<'a> {
    id: &'a str,
    decision: &'a str,
    options: &'a [String],
    risk: &'a str,
}

fn opaque_id(index: usize, total: usize) -> String {
    let width = total.to_string().len().max(2);
    format!("q{:0width$}", index + 1)
}

pub fn parse_groups(
    output: &str,
    known: &BTreeSet<String>,
) -> std::result::Result<Vec<(String, Vec<String>)>, String> {
    let body = json_object(output).ok_or("the output contains no JSON object")?;
    let value: Value =
        serde_json::from_str(body).map_err(|e| format!("the output is not valid JSON: {e}"))?;
    let items = value
        .get("groups")
        .and_then(Value::as_array)
        .ok_or("the JSON has no `groups` array")?;
    let mut seen = BTreeSet::new();
    let mut groups = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let number = index + 1;
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .ok_or(format!("group {number} has no `name`"))?;
        let ids = item
            .get("ids")
            .and_then(Value::as_array)
            .ok_or(format!("group {number} has no `ids` list"))?;
        if ids.is_empty() {
            return Err(format!("group {number} is empty"));
        }
        let mut members = Vec::new();
        for id in ids {
            let id = id
                .as_str()
                .ok_or(format!("group {number} has an id that is not a string"))?;
            if !known.contains(id) {
                return Err(format!("group {number} cites unknown id `{id}`"));
            }
            if !seen.insert(id.to_string()) {
                return Err(format!("id `{id}` is in more than one group"));
            }
            members.push(id.to_string());
        }
        groups.push((name.to_string(), members));
    }
    Ok(groups)
}

pub fn group(layout: &Layout, config: &Config, opts: StepOptions) -> Result<GroupSummary> {
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    refuse_published(&manifest)?;
    let (normalized, normalized_sha) = load_normalized(layout, &manifest)?;
    let input = format!("normalized#{}", &normalized_sha[..16]);
    let proposal_path = layout.task_dir(&manifest.id).join(PROPOSED);
    let ids_path = layout.task_dir(&manifest.id).join(OPAQUE_IDS);

    if !opts.rerun
        && let Some(attempt) = llm::latest(&manifest, GROUP_STEP, &input)
        && attempt.state == LlmState::Done
        && proposal_path.is_file()
        && ids_path.is_file()
    {
        let proposal: Proposal = read_json(&proposal_path)?;
        let mapping: OpaqueIds = read_json(&ids_path)?;
        if proposal.attempt == attempt.dir
            && mapping.attempt == attempt.dir
            && mapping.normalized_sha256 == normalized_sha
        {
            return Ok(summary(&proposal, normalized.questions.len(), true));
        }
    }

    let rules = grouping_rules(&freeze.read_frozen(NORMALIZER_BRIEF)?)?;
    let template = freeze.read_frozen(GROUP_PROMPT)?;
    let seed = new_seed();
    let mut order: Vec<usize> = (0..normalized.questions.len()).collect();
    SeededRng::new(seed).shuffle(&mut order);
    let total = order.len();
    let mut opaque_ids = BTreeMap::new();
    let mut items = Vec::new();
    for (position, index) in order.iter().enumerate() {
        let question = &normalized.questions[*index];
        let id = opaque_id(position, total);
        opaque_ids.insert(id.clone(), question.id.clone());
        items.push((id, question));
    }
    let list: Vec<ListItem> = items
        .iter()
        .map(|(id, q)| ListItem {
            id,
            decision: &q.entry.decision,
            options: &q.entry.options,
            risk: &q.entry.risk,
        })
        .collect();
    let list_json = serde_json::to_vec_pretty(&list)?;
    let known: BTreeSet<String> = opaque_ids.keys().cloned().collect();

    let agent = open_agent(config, &freeze, opts.agent)?;
    let (attempt, result) = llm::run_step(
        layout,
        &freeze,
        &agent,
        &mut manifest,
        StepRequest {
            step: GROUP_STEP,
            input: &input,
            staged: vec![(LIST_INPUT.to_string(), list_json)],
            workdir: None,
            own_worktree: None,
        },
        |inputs| {
            render(
                brief_body(&template),
                &[
                    ("GROUPING_RULES", &rules),
                    ("LIST_FILE", &path_text(&inputs.join(LIST_INPUT))),
                ],
            )
        },
        |output| parse_groups(output, &known),
    )?;
    let proposed = match result {
        Ok(groups) => groups,
        Err(reason) => bail!(
            "the {GROUP_STEP} attempt {} was {}: {reason}; run `rsdd-eval blind group {}` again to retry as a new attempt",
            attempt.dir,
            attempt.state.describe(),
            manifest.id
        ),
    };

    let mut grouped = BTreeSet::new();
    let mut groups = Vec::new();
    for (name, mut members) in proposed {
        members.sort();
        grouped.extend(members.iter().cloned());
        groups.push(Group { name, members });
    }
    let mut added_alone = Vec::new();
    let mut questions = BTreeMap::new();
    for (id, question) in &items {
        questions.insert(id.clone(), question.entry.clone());
        if !grouped.contains(id) {
            added_alone.push(id.clone());
            groups.push(Group {
                name: question.entry.decision.clone(),
                members: vec![id.clone()],
            });
        }
    }
    // Sorted by opaque id, not by source position: the source order follows
    // the variants and would show the human which method asked what.
    groups.sort_by(|a, b| a.members[0].cmp(&b.members[0]));
    let mapping = OpaqueIds {
        schema: 1,
        task: manifest.id.clone(),
        attempt: attempt.dir.clone(),
        seed: seed_text(seed),
        normalized_sha256: normalized_sha,
        ids: opaque_ids,
        added_alone,
    };
    let proposal = Proposal {
        schema: 2,
        task: manifest.id.clone(),
        attempt: attempt.dir.clone(),
        questions,
        groups,
    };
    write_json(&ids_path, &mapping)?;
    write_json(&proposal_path, &proposal)?;
    Ok(summary(&proposal, normalized.questions.len(), false))
}

fn summary(proposal: &Proposal, questions: usize, reused: bool) -> GroupSummary {
    GroupSummary {
        attempt: proposal.attempt.clone(),
        reused,
        questions,
        groups: proposal.groups.len(),
        merged: proposal
            .groups
            .iter()
            .filter(|g| g.members.len() > 1)
            .count(),
    }
}

fn validate_groups(groups: &[Group], known: &BTreeSet<&str>, file: &str) -> Result<()> {
    let mut seen = BTreeSet::new();
    for (index, group) in groups.iter().enumerate() {
        let number = index + 1;
        if group.name.trim().is_empty() {
            bail!("{file}: group {number} has no name");
        }
        if group.members.is_empty() {
            bail!("{file}: group {number} ({}) has no members", group.name);
        }
        for member in &group.members {
            if !known.contains(member.as_str()) {
                bail!("{file}: group {number} names unknown question `{member}`");
            }
            if !seen.insert(member.as_str()) {
                bail!("{file}: question `{member}` is in more than one group");
            }
        }
    }
    let missing: Vec<&str> = known.difference(&seen).copied().collect();
    if !missing.is_empty() {
        bail!(
            "{file}: every question must be in exactly one group; missing: {}",
            missing.join(", ")
        );
    }
    Ok(())
}

pub struct PublishOptions<'a> {
    pub task: &'a str,
    pub accept_proposal: bool,
    pub agent: Option<&'a str>,
    pub rerun: bool,
}

struct Wording {
    entry: BlindEntry,
    by: &'static str,
    attempt: Option<String>,
}

#[derive(Serialize)]
struct MergeItem<'a> {
    decision: &'a str,
    options: &'a [String],
    risk: &'a str,
}

// The members are staged without ids, sorted by their text, so the merge
// session sees neither the variants nor their order.
fn merge_list(members: &[&NormalizedQuestion]) -> Result<Vec<u8>> {
    let mut entries: Vec<&BlindEntry> = members.iter().map(|q| &q.entry).collect();
    entries.sort_by_key(|e| e.render());
    let items: Vec<MergeItem> = entries
        .iter()
        .map(|e| MergeItem {
            decision: &e.decision,
            options: &e.options,
            risk: &e.risk,
        })
        .collect();
    Ok(serde_json::to_vec_pretty(&items)?)
}

pub fn publish(layout: &Layout, config: &Config, opts: PublishOptions) -> Result<PublishSummary> {
    let freeze = freeze::load(layout)?;
    freeze.verify()?;
    let mut manifest = Manifest::load(layout, opts.task)?;
    refuse_published(&manifest)?;
    let dir = layout.task_dir(&manifest.id);
    for name in [BLIND, MARKS, KEY, BLIND_META, NOTES] {
        if dir.join(name).exists() {
            bail!(
                "{name} already exists although the task is not published; remove the partial output by hand and publish again"
            );
        }
    }
    let (normalized, normalized_sha) = load_normalized(layout, &manifest)?;
    let ids_path = dir.join(OPAQUE_IDS);
    if !ids_path.is_file() {
        bail!(
            "{OPAQUE_IDS} does not exist; run `rsdd-eval blind group {}` first",
            manifest.id
        );
    }
    let mapping: OpaqueIds = read_json(&ids_path)?;
    if mapping.normalized_sha256 != normalized_sha {
        bail!(
            "{OPAQUE_IDS} was made from an older {NORMALIZED}; run `rsdd-eval blind group {}` again",
            manifest.id
        );
    }
    let groups_path = dir.join(GROUPS);
    let proposal_path = dir.join(PROPOSED);
    let (file, groups_from, groups_file) = match (groups_path.is_file(), opts.accept_proposal) {
        (true, true) => bail!(
            "{GROUPS} exists, so publish would use it; drop --accept-proposal, or remove {GROUPS} to publish the proposal"
        ),
        (true, false) => (read_json::<GroupsFile>(&groups_path)?, "human", GROUPS),
        (false, true) => {
            if !proposal_path.is_file() {
                bail!(
                    "{PROPOSED} does not exist; run `rsdd-eval blind group {}` first",
                    manifest.id
                );
            }
            (
                read_json::<GroupsFile>(&proposal_path)?,
                "proposal",
                PROPOSED,
            )
        }
        (false, false) => bail!(
            "{GROUPS} does not exist; copy {PROPOSED} to {GROUPS} and correct the groups, or pass --accept-proposal to publish the proposal unreviewed"
        ),
    };
    // Opaque ids are drawn anew by every `blind group` attempt, so a groups
    // file made from another attempt would be translated to the wrong questions.
    if file.attempt.as_deref() != Some(mapping.attempt.as_str()) {
        bail!(
            "{groups_file} is not based on the current proposal ({}); copy {PROPOSED} to {GROUPS} again and redo the corrections",
            mapping.attempt
        );
    }
    let known: BTreeSet<&str> = mapping.ids.keys().map(String::as_str).collect();
    validate_groups(&file.groups, &known, groups_file)?;
    let groups_sha = sha256_file(&dir.join(groups_file))?;
    let ids_sha = sha256_file(&ids_path)?;

    let by_id: BTreeMap<&str, &NormalizedQuestion> = normalized
        .questions
        .iter()
        .map(|q| (q.id.as_str(), q))
        .collect();
    let position: BTreeMap<&str, usize> = normalized
        .questions
        .iter()
        .enumerate()
        .map(|(i, q)| (q.id.as_str(), i))
        .collect();
    let mut canonical: Vec<Group> = file
        .groups
        .into_iter()
        .map(|g| {
            let mut members: Vec<String> = g
                .members
                .iter()
                .map(|m| mapping.ids[m.as_str()].clone())
                .collect();
            members.sort_by_key(|m| position[m.as_str()]);
            Group {
                name: g.name,
                members,
            }
        })
        .collect();
    canonical.sort_by_key(|g| position[g.members[0].as_str()]);

    let task_text = fs::read(dir.join(TASK_TEXT))?;
    let mut agent = None;
    let mut template = None;
    let mut wordings = Vec::new();
    let mut failures = Vec::new();
    let (mut merge_ran, mut merge_reused) = (0, 0);
    for group in &canonical {
        if group.members.len() == 1 {
            wordings.push(Wording {
                entry: by_id[group.members[0].as_str()].entry.clone(),
                by: MEMBER_WORDING,
                attempt: None,
            });
            continue;
        }
        let members: Vec<&NormalizedQuestion> =
            group.members.iter().map(|m| by_id[m.as_str()]).collect();
        let list = merge_list(&members)?;
        let input = format!("group#{}", &sha256_bytes(&list)[..16]);
        let previous = llm::latest(&manifest, MERGE_STEP, &input).cloned();
        if let Some(attempt) = previous.filter(|a| a.state == LlmState::Done && !opts.rerun) {
            let text = stored_output(layout, &manifest, &attempt)?;
            let entry = parse_entry(&text).map_err(|e| {
                anyhow::anyhow!("the stored output of {} is not valid: {e}", attempt.dir)
            })?;
            wordings.push(Wording {
                entry,
                by: GROUP_WORDING,
                attempt: Some(attempt.dir),
            });
            merge_reused += 1;
            continue;
        }
        if template.is_none() {
            template = Some(freeze.read_frozen(MERGE_PROMPT)?);
        }
        let template = template.as_deref().expect("template");
        let agent = lazy_agent(&mut agent, config, &freeze, opts.agent)?;
        let (attempt, result) = llm::run_step(
            layout,
            &freeze,
            agent,
            &mut manifest,
            StepRequest {
                step: MERGE_STEP,
                input: &input,
                staged: vec![
                    (TASK_INPUT.to_string(), task_text.clone()),
                    (LIST_INPUT.to_string(), list),
                ],
                workdir: None,
                own_worktree: None,
            },
            |inputs| {
                render(
                    brief_body(template),
                    &[
                        ("TASK_FILE", &path_text(&inputs.join(TASK_INPUT))),
                        ("LIST_FILE", &path_text(&inputs.join(LIST_INPUT))),
                    ],
                )
            },
            parse_entry,
        )?;
        merge_ran += 1;
        match result {
            Ok(entry) => wordings.push(Wording {
                entry,
                by: GROUP_WORDING,
                attempt: Some(attempt.dir),
            }),
            Err(reason) => failures.push(format!(
                "{} was {}: {reason}",
                attempt.dir,
                attempt.state.describe()
            )),
        }
    }
    if !failures.is_empty() {
        bail!(
            "{} merged groups got no wording:\n  {}\nrun `rsdd-eval blind publish {}` again to retry them as new attempts; finished ones are kept",
            failures.len(),
            failures.join("\n  "),
            manifest.id
        );
    }

    let seed = new_seed();
    let mut rng = SeededRng::new(seed);
    let mut order: Vec<usize> = (0..canonical.len()).collect();
    rng.shuffle(&mut order);

    let published_at = now();
    let mut key = Vec::new();
    let mut entries = Vec::new();
    let mut blind = format!(
        "# Blind questions, task {}\n\nEach question below is one decision about the task in `task.md`. Mark each one `important` or `not important` in `marks.md`.\n",
        manifest.id
    );
    let mut marks = format!(
        "# Marks, task {}\n\nrater.kind: {RATER_KIND}\n\nWrite `important` or `not important` after the number of each question in `blind.md`.\n\n",
        manifest.id
    );
    for (position, index) in order.iter().enumerate() {
        let number = position + 1;
        let group = &canonical[*index];
        let wording = &wordings[*index];
        blind.push_str(&format!("\n## {number}\n\n{}", wording.entry.render()));
        marks.push_str(&format!("{number}:\n"));
        key.push(KeyEntry {
            number,
            sources: group.members.clone(),
        });
        entries.push(BlindMetaEntry {
            number,
            group: group.name.clone(),
            members: group.members.clone(),
            wording: wording.by.to_string(),
            wording_attempt: wording.attempt.clone(),
        });
    }

    let meta = BlindMeta {
        schema: 2,
        task: manifest.id.clone(),
        seed: seed_text(seed),
        published_at: published_at.clone(),
        groups_from: groups_from.to_string(),
        groups_file: groups_file.to_string(),
        groups_sha256: groups_sha,
        opaque_ids_sha256: ids_sha,
        proposal_attempt: mapping.attempt.clone(),
        normalized_sha256: normalized_sha,
        entries,
    };
    let shown: BTreeMap<usize, &BlindEntry> = order
        .iter()
        .enumerate()
        .map(|(position, index)| (position + 1, &wordings[*index].entry))
        .collect();
    let notes = render_notes(&manifest.id, &meta, &by_id, &shown);
    let key_file = KeyFile {
        schema: 1,
        task: manifest.id.clone(),
        questions: key,
    };
    let mut recorded = Vec::new();
    for (name, bytes) in [
        (KEY, json_bytes(&key_file)?),
        (BLIND_META, json_bytes(&meta)?),
        (NOTES, notes.into_bytes()),
        (BLIND, blind.into_bytes()),
    ] {
        recorded.push((name, write_raw(&dir.join(name), &bytes)?));
    }
    write_marks_file(&dir.join(MARKS), &marks)?;
    if groups_from == "human" {
        fs::set_permissions(&groups_path, fs::Permissions::from_mode(0o444))?;
    }
    fs::set_permissions(&ids_path, fs::Permissions::from_mode(0o444))?;
    for (name, hash) in recorded {
        manifest.files.insert(name.to_string(), hash);
    }
    manifest
        .files
        .insert(groups_file.to_string(), meta.groups_sha256.clone());
    manifest
        .files
        .insert(OPAQUE_IDS.to_string(), meta.opaque_ids_sha256.clone());
    manifest.blind = Some(BlindRecord {
        published_at,
        questions: canonical.len(),
        groups_from: groups_from.to_string(),
    });
    manifest.save(layout)?;
    Ok(PublishSummary {
        questions: canonical.len(),
        sources: normalized.questions.len(),
        groups_from: groups_from.to_string(),
        merge_ran,
        merge_reused,
    })
}

fn json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn write_marks_file(path: &Path, text: &str) -> Result<()> {
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("refusing to overwrite {}", path.display()))?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn quote(text: &str) -> String {
    text.trim_end()
        .lines()
        .map(|line| {
            if line.is_empty() {
                ">".to_string()
            } else {
                format!("> {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_notes(
    task: &str,
    meta: &BlindMeta,
    by_id: &BTreeMap<&str, &NormalizedQuestion>,
    shown: &BTreeMap<usize, &BlindEntry>,
) -> String {
    let mut notes = format!(
        "# Blinding notes, task {task}\n\nGenerated by `rsdd-eval blind publish` at {}. Seed `{}`. Groups from {} (`{}`, sha256 `{}`), opaque ids from `{OPAQUE_IDS}` (sha256 `{}`, {}). Rewrites from `{NORMALIZED}` (sha256 `{}`).\n",
        meta.published_at,
        meta.seed,
        meta.groups_from,
        meta.groups_file,
        meta.groups_sha256,
        meta.opaque_ids_sha256,
        meta.proposal_attempt,
        meta.normalized_sha256
    );
    if meta.groups_from == "human" {
        notes.push_str("\nThe human edited the groups file and so saw the grouped question texts before marking.\n");
    }
    let merged = meta.entries.iter().filter(|e| e.members.len() > 1).count();
    notes.push_str(&format!(
        "\n{} source questions became {} blind questions; {merged} blind questions merge more than one source question.\n",
        by_id.len(),
        meta.entries.len()
    ));
    for entry in &meta.entries {
        notes.push_str(&format!(
            "\n## Blind question {}: {}\n\n",
            entry.number, entry.group
        ));
        if entry.members.len() > 1 {
            notes.push_str(&format!("Merged: {}.\n", entry.members.join(", ")));
            notes.push_str(&format!(
                "Wording shown: written for the whole group ({}):\n\n{}\n",
                entry.wording_attempt.as_deref().unwrap_or("no attempt"),
                quote(&shown[&entry.number].render())
            ));
        } else {
            notes.push_str(&format!("Single source question: {}.\n", entry.members[0]));
            notes.push_str("Wording shown: the rewrite of the only member.\n");
        }
        for member in &entry.members {
            let question = by_id[member.as_str()];
            notes.push_str(&format!(
                "\n### {member}\n\nOriginal:\n\n{}\n\nRewrite ({}):\n\n{}\n",
                quote(&question.original),
                question.attempt,
                quote(&question.entry.render())
            ));
        }
    }
    notes
}

pub fn proposal_exists(layout: &Layout, manifest: &Manifest) -> bool {
    layout.task_dir(&manifest.id).join(PROPOSED).is_file()
}

pub fn normalized_exists(layout: &Layout, manifest: &Manifest) -> bool {
    layout.task_dir(&manifest.id).join(NORMALIZED).is_file()
}

pub fn ensure_collect_allowed(manifest: &Manifest) -> Result<()> {
    if is_published(manifest) {
        bail!(
            "the blind questions of task {} are published; collecting again would change the questions behind them",
            manifest.id
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_parse_and_render_in_the_blind_format() {
        let output = "Sure.\n```\n**Decision:** How long data is kept,\nand by whom.\n**Options:**\n- forever\n- 30 days, then\n  deleted\n**Risk:** storage grows.\n```\n";
        let entry = parse_entry(output).unwrap();
        assert_eq!(entry.decision, "How long data is kept, and by whom.");
        assert_eq!(entry.options, ["forever", "30 days, then deleted"]);
        assert_eq!(
            entry.render(),
            "**Decision:** How long data is kept, and by whom.\n**Options:**\n- forever\n- 30 days, then deleted\n**Risk:** storage grows.\n"
        );
        assert_eq!(parse_entry(&entry.render()).unwrap(), entry);
    }

    #[test]
    fn incomplete_or_traced_entries_are_rejected() {
        let cases = [
            ("**Options:**\n- a\n**Risk:** r", "follow **Decision:**"),
            ("**Decision:** d\n**Options:**\n**Risk:** r", "no options"),
            ("**Decision:** d\n**Options:**\n- a", "no **Risk:**"),
            (
                "**Decision:** d\n**Risk:** r\n**Options:**\n- a",
                "follow **Options:**",
            ),
            (
                "**Decision:** d `x.rs`\n**Options:**\n- a\n**Risk:** r",
                "backticks",
            ),
            (
                "**Decision:** d\n**Options:** a, b\n**Risk:** r",
                "one per line",
            ),
        ];
        for (output, expected) in cases {
            let error = parse_entry(output).unwrap_err();
            assert!(error.contains(expected), "{output}: {error}");
        }
    }

    #[test]
    fn grouping_rules_come_from_the_end_of_the_brief() {
        let brief = "# Brief\n\n---\n\nRewrite.\n\nAfter all questions are normalised, group them.\nReturn lists.\n";
        assert_eq!(
            grouping_rules(brief).unwrap(),
            "After all questions are normalised, group them.\nReturn lists."
        );
        assert!(grouping_rules("# Brief\n\n---\n\nRewrite.\n").is_err());
    }

    #[test]
    fn groups_must_cite_known_ids_once() {
        let known: BTreeSet<String> = ["q01", "q02", "q03"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let groups = parse_groups(
            r#"x {"groups": [{"name": "A", "ids": ["q01", "q03"]}]} y"#,
            &known,
        )
        .unwrap();
        assert_eq!(
            groups,
            [("A".to_string(), vec!["q01".to_string(), "q03".to_string()])]
        );
        let twice =
            r#"{"groups": [{"name": "A", "ids": ["q01"]}, {"name": "B", "ids": ["q01", "q02"]}]}"#;
        assert!(
            parse_groups(twice, &known)
                .unwrap_err()
                .contains("more than one group")
        );
        let empty = r#"{"groups": [{"name": "A", "ids": []}]}"#;
        assert!(parse_groups(empty, &known).unwrap_err().contains("empty"));
        assert_eq!(opaque_id(0, 5), "q01");
        assert_eq!(opaque_id(99, 120), "q100");
    }

    #[test]
    fn the_seed_reproduces_the_shuffle() {
        let shuffled = |seed| {
            let mut items: Vec<usize> = (0..20).collect();
            SeededRng::new(seed).shuffle(&mut items);
            items
        };
        assert_eq!(shuffled(7), shuffled(7));
        assert_ne!(shuffled(7), shuffled(8));
        let mut sorted = shuffled(7);
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());
    }
}
