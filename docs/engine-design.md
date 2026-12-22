# Evaluation engine: design note

`rsdd-eval` is a single Rust binary that runs the evaluation described in
[`evaluation.md`](evaluation.md) for one task at a time and aggregates the
results. It automates the procedure that produced the first, hand-run task
report.

This note describes the engine as built. Every choice the task left open was
confirmed by the human and is recorded, with its consequence, in
[`DECISIONS.md`](../DECISIONS.md); the decision numbers below refer to it.

## Source layout

```
engine/                      Cargo crate, binary `rsdd-eval`
  src/main.rs                CLI (clap)
  src/task.rs                task manifest, step state, gating
  src/worktree.rs            git worktrees, diff capture
  src/agent/mod.rs           AgentCli trait, session request/result types
  src/agent/claude.rs        Claude Code adapter
  src/agent/pi.rs            pi adapter
  src/variant/{grill,control,rsdd}.rs
  src/collect.rs             parse raw outputs into questions.json
  src/sections.rs            parse numbered question sections
  src/blind.rs               normalise, group, merge, shuffle, key
  src/mark.rs                human marking
  src/llm.rs                 attempts of LLM steps
  src/analysis.rs            match and silent steps
  src/reference.rs           reference list parsing
  src/score.rs               primary and secondary measures
  src/report.rs              task report and summary rendering
  src/import.rs              import of hand-run tasks (task 1)
  src/config.rs, freeze.rs, util.rs
  tests/                     integration tests on made-up data, fake agent CLI
eval/prompts/                engine-owned prompts:
  grill.md                   opening prompt of the grill session
  extract-grill.md           split a grill-me transcript into questions
  normalize.md               rewrite one question as Decision, Options, Risk
  group.md                   propose duplicate groups (wraps the grouping
                             instructions of normalizer-brief.md)
  merge.md                   one neutral wording for a merged group
  match.md                   propose reference-list matches
  silent.md                  propose silent decisions in the RSDD diff
```

Test fixtures use made-up data from an unrelated domain; nothing from a real
task's raw files goes into the repository (decision 23).

Briefs that already exist are used as they are and never copied into the
engine: `skills/rsdd/agents/coder.md`, `skills/rsdd/agents/reviewer.md`,
`eval/control-brief.md`, `eval/normalizer-brief.md`. None of them is changed.
`normalizer-brief.md` is used only for its grouping instructions; rewriting
uses `eval/prompts/normalize.md`, because the blind format keeps a Risk line
that the frozen brief removes (`DECISIONS.md`, decision 2).

Libraries: `clap`, `serde`, `serde_json`, `toml`, `anyhow`, `sha2`,
`rand` + `rand_chacha` (seeded shuffle), `time`, `uuid`.

## Data layout on disk

All run data lives in an **evaluation root** given by `--root` or
`RSDD_EVAL_ROOT`. There is no default. The tool refuses a root that lies
inside the RSDD repository or inside the target repository, so private data
never lands in a public tree.

```
<root>/
  eval.toml                  model, effort, agent adapters, grill-me skill path
  freeze.json                frozen setup (see "Freeze")
  summary.md, summary.json   output of `aggregate`
  tasks/<task-id>/
    task.json                manifest: repo, base commit, index, variant order,
                             step state, file hashes, tool version
    public/                  the blind view: the only directory the human is
      task.md                pointed to before marking is locked
      blind.md
      marks.md               filled in by the human, or written by `mark`
    sealed/                  never shown to the human before marks are locked,
      reference.md           never passed to a variant agent
      normalized.json        source question id -> normalised text
      opaque-ids.json        opaque id -> source question id (decision 15)
      groups.proposed.json   grouping proposed by the grouper, opaque ids only
      groups.json            the human's edited copy, opaque ids only
      key.json               blind number -> source question ids
      blind.json             shuffle seed, wording per group, groups_from
      notes.md               every merge and wording choice, generated
    runs/<variant>/          variant = grill | control | rsdd
      <NNN>/                 one directory per attempt (decision 8)
        raw/                 written once, then made read-only
          prompt.<role>.md   rendered prompt as sent
          session.<role>.*   native transcript copy from the agent CLI
          output.<role>.md   final text of the session
          rsdd.diff          (rsdd only) captured right after the coder ends
        run.json             sessions, model, timestamps, exit codes, hashes,
                             violations
      transcript.jsonl       derived from the latest attempt
      questions.json         derived: questions in the common format
    llm/<step>/<NNN>/        one directory per attempt of an LLM step
      prompt.md, output.md, meta.json (agent, model, session id, timestamps)
    scoring/
      matching.proposed.json, matching.json
      silent.proposed.json, silent.json
      threats.md             extra threats written by the human (optional)
      scoring.json           all numbers of the report
      report.md              the task report
```

Worktrees and agent staging live outside the evaluation root, under
`$XDG_CACHE_HOME/rsdd-eval/` (fallback `~/.cache/rsdd-eval/`):

```
worktrees/<task-id>/<variant>/        detached worktree at the base commit
staging/<task-id>/<variant>/<role>/   files the agent may read: task.md,
                                      diff.patch (reviewer), the agent's
                                      isolated config home
```

### Common question format

`runs/<variant>/questions.json`:

```json
{
  "schema": 1,
  "task": "t02",
  "variant": "rsdd",
  "agent": "claude", "agent_version": "…", "model": "…", "effort": "…",
  "sessions": [{"role": "coder", "id": "…"}, {"role": "reviewer", "id": "…"}],
  "questions": [
    {"id": "rsdd-1", "rank": 1, "text": "<verbatim question block>",
     "source": {"file": "raw/output.reviewer.md", "lines": [3, 14]},
     "shown_at": null, "answered_at": null}
  ]
}
```

Source ids carry the variant name and exist only in `runs/` and `sealed/`.
Blind questions are numbered `1..n` in `public/` with no other id.

`task.json` has `source.kind` (`"repo"` now) and the header of `marks.md`
has `rater.kind` (`"human"` now), so a benchmark runner can later add task
sources and raters without changing the question, key or scoring formats.

## Commands

Every command takes `<task-id>` except `freeze` and `aggregate`. Every command
checks the manifest, refuses to run if its prerequisites are missing, and is
safe to run again: it never overwrites a raw file and only regenerates
derived files.

| Command | What it does |
| --- | --- |
| `freeze` | Writes `freeze.json`: RSDD repository commit and sha256 of the frozen briefs, `SKILL.md` and `eval/prompts/*.md`, grill-me skill commit, model, effort, agent CLI and version. Refuses if it exists. |
| `init <task-id> --repo <path> --base <rev> --task <file> --reference <file>` | Refuses without a non-empty reference list. Resolves `--base` to a full commit. Copies the task text to `public/task.md` and the reference list to `sealed/reference.md`. Assigns the task index (next free) and the variant order. |
| `run <task-id> <variant> [--agent <name>] [--retry]` | Creates the variant's worktree if needed and runs the variant (see "Variants"). Refuses if the frozen files' hashes or the agent CLI version differ from `freeze.json` (decision 10), or if the variant is not next in the recorded order (`--out-of-order` overrides and is recorded). A failed or interrupted variant is run again only with `--retry`, as a new attempt; a finished one is never re-run (decisions 8, 12, 13). |
| `collect <task-id> <variant>` | Builds `transcript.jsonl` and `questions.json` from `raw/`. For grill, runs the `extract-grill` LLM step. |
| `blind normalize <task-id>` | One fresh normaliser session per source question with `eval/prompts/normalize.md`, inputs: task text and the question alone. Writes `sealed/normalized.json`. Requires all three variants collected. |
| `blind group <task-id>` | One session with the full normalised list under fresh opaque ids, prompt `eval/prompts/group.md` with the grouping instructions of `normalizer-brief.md`. Writes `groups.proposed.json` (opaque ids only) and `sealed/opaque-ids.json`. |
| `blind publish <task-id> [--accept-proposal] [--agent <name>] [--rerun]` | Uses `groups.json` (the human's edited copy, opaque ids) or the proposal if `--accept-proposal`, and translates the ids through `opaque-ids.json`. For each merged group, runs the LLM step `merge` for one neutral wording (decision 16). Draws a seed, shuffles, numbers. Writes `public/blind.md` (each entry: Decision, Options, Risk; see "Blind format") and `public/marks.md` (empty marks), `sealed/key.json`, `sealed/blind.json`, `sealed/notes.md`. |
| `mark <task-id>` | Shows each blind question from `public/blind.md` and asks `important` / `not important`; writes `public/marks.md`. The human may fill `marks.md` by hand instead. Never pre-fills. Refuses until 24 hours after the last recorded answer in the task (`--no-wait` overrides and is recorded). |
| `mark <task-id> --lock` | Validates that every blind question has exactly one mark, records the sha256 of `marks.md` and opens the sealed files to the later steps. |
| `match <task-id>` | LLM step `match.md`: inputs are the reference list and the blind questions the human marked (decision 18). Proposes, per reference item and question, a match type (`full` / `partial`), a reading (`strict` / `lenient`) and a one-line reason. Writes `matching.proposed.json`. |
| `silent <task-id>` | LLM step `silent.md`: inputs are the reference items RSDD did not cover under the strict reading, `rsdd.diff` and the rsdd worktree (read-only). Proposes a verdict per item (`decided silently` / `partly` / `not decided`) with `path:line` evidence. Writes `silent.proposed.json`. |
| `report <task-id> [--accept-proposals]` | Uses `matching.json` and `silent.json` (the human's corrected copies) or the proposals if `--accept-proposals`. Verifies all recorded hashes. Writes `scoring.json` and `report.md`. Runs no LLM. |
| `aggregate [<task-id>...]` | All tasks with a report, or the ones given. Writes `summary.md` and `summary.json`. |
| `status <task-id>` | Prints the step state and the next command to run. |
| `clean <task-id>` | Removes the task's worktrees and staging with `git worktree remove`. Refuses before `report`. |
| `import <task-id> --from <dir> --order <G,R,K> [--model] [--agent] [--repo] [--base]` | Imports a hand-run task (task 1) from `grill.md`, `control.md`, `rsdd.md`, `blind.md`, `marks.md`, `key.json`, `my-list.md`, `rsdd.diff` and `task.md` into the layout above as raw files, with missing metadata recorded as `null`. Reads key entries of the form `{"source": "grill.md", "question": 6}`, marks in English or Russian (an unclear mark line stops the import, decision 21), and marks written inline in `blind.md`, which are checked against `marks.md` and removed from the derived blind view. Without `--repo`, a full 40-hex `--base` is recorded as the base commit (decision 22). The task takes the next slot of the order table; its real order is noted (decision 20). It then continues at `match` or `report`. |

Every LLM step accepts `--rerun`, which creates a new attempt directory
`llm/<step>/<NNN+1>/` and points the manifest at it. Old attempts stay.

## Variants

All sessions of all variants use the model and effort from `freeze.json`.
Each session is a new agent session with its own isolated config home (see
"Agent CLIs"), so no memory, user instructions or other skills are loaded.

**grill.** Interactive. The tool opens the agent CLI in the current terminal,
in the grill worktree, with only the grill-me and grilling skills installed
from the commit in `freeze.json`, and the task text invoking grill-me. The
human answers in the session and exits it. `collect` copies the native
transcript and runs `extract-grill`, which splits assistant turns that were
followed by a human reply into single questions. Each extracted question must
be a verbatim substring of the transcript, or `collect` rejects the attempt.
Shown and answered timestamps come from the transcript.

**control.** Headless, in the control worktree, prompt is
`eval/control-brief.md` with `{{TASK_FILE}}` and `{{REPO_DIR}}` substituted.
`collect` parses the `### N.` sections of the output. The worktree must be
unchanged afterwards; a change is recorded in `run.json` as a violation.

**rsdd.** Eval mode of the RSDD cycle, run by the engine with the skill's own
briefs, steps 1 to 4 of `SKILL.md`, no human answers, no fixer:

1. coder session with `coder.md` in the rsdd worktree;
2. the engine captures `raw/rsdd.diff` with the algorithm of `SKILL.md`
   step 3, immediately after the coder ends;
3. if added lines contain comments, the run stops with state
   `needs-human: comments`, and `run ... --continue` or `--abort` resolves it;
4. reviewer session with `reviewer.md`, fresh context, given only the task,
   the diff and the worktree;
5. the engine checks the reviewer output against the rules of `SKILL.md`
   step 4 and, on a violation, resumes the same reviewer session once with
   the violation named.

`collect` parses the `### N.` sections under "Decisions to confirm".
`SKILL.md` and the briefs are not changed.

## Variant order

The order for task index `i` is row `((i - 1) mod 5) + 1` of the order table
in `evaluation.md` (T1 G R K, T2 R K G, T3 K G R, T4 G K R, T5 R G K).
It is written to `task.json` at `init`, together with the actual order and
start time of each run.

## Blind format

Each blind question in `public/blind.md` has three parts:

```
**Decision:** <what has to be decided, in one or two plain sentences>
**Options:**
- <option, neutral short phrase>
- ...
**Risk:** <what goes wrong if this is decided wrongly, in one plain sentence>
```

`eval/prompts/normalize.md` applies the rules of `normalizer-brief.md` for
Decision and Options. For Risk it keeps the original's risk with the same
method traces removed (no code references, no wording that shows whether code
exists, no recommendation). If the original states no risk, the normaliser
writes one from the decision itself, so every entry has the same three parts
and the presence of a risk does not reveal the method.

## Blindness

Blindness is enforced by where files live and what each process is given:

- **Variant agents** run with their working directory in their own worktree
  and read inputs only from their staging directory. Neither is under the
  evaluation root. No prompt, argument or environment variable passed to them
  contains a path under the evaluation root or another variant's worktree.
  Adapters that support permission rules deny reads of the evaluation root
  and of the other worktrees (Claude Code: `permissions.deny` in the isolated
  `settings.json`).
- **The normaliser, grouper and merger** run in an empty staging directory
  with no repository. They see one question, the opaque-id list or one
  group's members, never a variant name or source id. The groups file the
  human may edit shows opaque ids only; the mapping stays in
  `sealed/opaque-ids.json` (decision 15).
- **The reference list** is copied to `sealed/` at `init` and read only by
  `match`, `silent` and `report`, which refuse to run before every variant is
  collected and marks are locked.
- **The human** is pointed only to `public/` until `mark --lock`. `blind.md`
  contains no variant names, source ids, counts per variant or ordering
  signal. `key.json`, `notes.md` and `runs/` stay in `sealed/` and `runs/`,
  and no command prints from them before the lock. `status` reports progress
  without question texts.
- **Marks** are locked by hash. `report` refuses if `marks.md` changed after
  the lock.

## Scoring

From `key.json` and the locked marks:

- **Asked** by a variant: the number of distinct blind questions that contain
  at least one of its source questions (decision 5). A blind question shared
  by two variants counts for both; a repeat within a variant counts once.
  Questions over the limit of 5 count too, and the violation is reported
  (decision 14). The report's "N source questions became M blind questions"
  counts every occurrence in the key, repeats included (decision 24).
- **Important:** those of them marked important.
- **Share important:** important / asked, rounded to a whole percent. A
  variant that asked nothing is reported as `n/a`.

Secondary, from `matching.json`, which `match` builds from the blind
rewrites (decision 18): an item is covered by a variant if one of
its blind questions matches it under the strict reading; the lenient count
adds lenient matches. "Important questions not on the list" counts important
blind questions of the variant with no strict match. The sensitivity note is
generated from the difference between the strict and lenient counts.

The silent-decision section lists, for each reference item RSDD did not
cover, the verdict and the `path:line` evidence from `silent.json`. The tool
checks that each cited path is in `rsdd.diff` and that the cited line exists
in the rsdd worktree at capture time.

Threats to validity are generated from recorded facts (task count, model,
rater, agent normaliser, grill answered interactively while control and RSDD
were not, blind format of imported tasks differing from Decision, Options,
Risk (task 1 showed Decision and Risk without Options), any `--out-of-order`, `--no-wait` or rule violation) and followed
by `scoring/threats.md` if present. The raw data list is generated from the
files present.

The report notes when the human reviewed the grouping (`groups_from` in
`blind.json`) and when an imported task ran in an order other than its table
slot (decision 20).

`report.md` follows the sections and table columns of the hand-run task-1
report. The
summary table has one row per task and variant (asked, important, share,
items covered) plus totals: summed counts, pooled share and mean per-task
share, and the two hypothesis criteria of `evaluation.md`. The precision
criterion stays "open" until all 5 planned tasks have a report; the current
mean is shown as its value (decision 19).

## Reproducibility

- `run.json` and each `llm/.../meta.json` store: base commit, worktree path,
  tool version (crate version and the RSDD repository commit), agent CLI name
  and version, model, effort, session ids, the rendered prompt files with
  their sha256, start and end timestamps, exit codes.
- Raw files are made read-only after writing and their sha256 is stored in
  `task.json`. Every command verifies the hashes of the files it reads.
- `report` and `aggregate` read only stored files and run no LLM, so running
  them again gives the same numbers.

## Agent CLIs

An agent CLI is an implementation of one trait:

```rust
trait AgentCli {
    fn name(&self) -> &str;
    fn version(&self) -> Result<String>;
    fn prepare_home(&self, home: &Path, skills: &[SkillDir], deny: &[PathBuf]) -> Result<Env>;
    fn run_headless(&self, req: &SessionRequest) -> Result<SessionResult>;
    fn resume_headless(&self, session: &SessionResult, prompt: &str) -> Result<SessionResult>;
    fn run_interactive(&self, req: &SessionRequest) -> Result<SessionResult>;
    fn transcript(&self, session: &SessionResult) -> Result<Transcript>;
}
```

- `SessionRequest`: prompt text, working directory, readable directories,
  model, effort, environment from `prepare_home`.
- `SessionResult`: session id, final text, path of the native transcript,
  start and end time, exit code.
- `Transcript`: turns with role, text and timestamp; written as
  `transcript.jsonl`.

`prepare_home` builds a fresh config home in the staging directory with only
the given skills, the CLI's credentials linked in, and deny rules where the
CLI supports them. If a CLI cannot load skills, the adapter inlines the skill
text into the prompt and records that in `run.json`.

Built-in adapters:

- `claude`: Claude Code. Headless via `claude -p --output-format json
  --model <m> --session-id <uuid>`, resume via `--resume`, interactive via
  `claude --model <m> --session-id <uuid> <prompt>`. Isolated home via
  `CLAUDE_CONFIG_DIR`. Transcript from the session's JSONL file.
- `pi`: the pi coding agent with the provider and model from `eval.toml`.
  Headless and interactive modes, session id and transcript location are
  taken from pi's own flags and session files; isolated home via pi's config
  directory override.

`eval.toml` selects the adapter and holds per-adapter settings (binary path,
extra arguments, provider):

```toml
agent = "pi"
model = "model-k9"
effort = "high"
grill_skills = "/path/to/mattpocock-skills"

[agents.claude]
bin = "claude"

[agents.pi]
bin = "pi"
provider = "openai"
```

Adding another CLI means adding one adapter file and registering its name.
Tests use a fake adapter that replays recorded sessions.
