# Evaluation protocol: RSDD vs. grill-me vs. control

Status: **task 1 run by hand; tasks 2–5 to be run with the engine.** The
procedure is automated by `rsdd-eval` (see [`engine-design.md`](engine-design.md));
every choice made while building it is recorded in
[`DECISIONS.md`](../DECISIONS.md). Where this protocol and `DECISIONS.md`
disagree, `DECISIONS.md` wins.

## Question

Does asking about decisions **after** the code exists (RSDD) surface more of
the important decisions a task leaves open, at a lower cost in human time,
than asking **before** the code exists?

The control variant separates the two things RSDD changes at once: *when* the
questions are asked (after code) and *how* they are filtered (the importance
rules and the 5-question limit from `reviewer-v2.md`).

## Variants

| Code | Variant | When questions are asked | Instructions |
|---|---|---|---|
| **G** | grill-me | before code | `grill-me` → `grilling` from [mattpocock/skills](https://github.com/mattpocock/skills), commit pinned at freeze |
| **R** | RSDD | after code | `skills/rsdd`: A codes, B reviews, the human answers. C is not run: the evaluation measures questions only |
| **K** | control | before code | [`eval/control-brief.md`](../eval/control-brief.md): the importance test, ranking and 5-question limit copied from `reviewer-v2.md`, with everything about the diff removed |

How each variant runs:

- **G** runs as designed: rounds continue until its design tree is empty, and
  every question from every round counts. This gives grill-me its best chance,
  which makes the comparison stricter for RSDD.
- **R** stops after B's questions are written. C is not run.
- **K** asks one round of at most 5 questions, then stops.

G is interactive: the human answers in the session and the engine records the
questions. R and K are headless and their questions are only collected. This
difference is reported as a threat to validity. Questions over the limit of 5
still count, and the violation is reported (decision 14).

## Freeze

Before the first task is run, `rsdd-eval freeze` writes `freeze.json` in the
evaluation root. It records:

- the commit of this repository and the sha256 of `reviewer-v2.md`, `coder.md`,
  `SKILL.md`, `eval/control-brief.md`, `eval/normalizer-brief.md` and
  `eval/prompts/*.md`;
- the grill-me skill commit used for G;
- the model ID and reasoning effort, the same for every session of every
  variant and every LLM step;
- the agent CLI and its version.

`run` refuses if a frozen file or the agent CLI version changed (decision 10).
If a frozen file must change, the runs done so far are discarded and the
evaluation restarts.

## Tasks

- **Five real tasks** from the human's own repositories, that the human would
  actually give a coding agent. None of them may be the account-deletion or
  note-export task, or any other task used while tuning RSDD.
- Small to medium size: one coherent change, not a multi-week feature.
- The human chooses the tasks and writes each task text **before any variant
  runs**. The text is frozen, and every variant gets it verbatim.
- Tasks are not chosen for being ambiguous in a way that favours either
  variant. Picking them is the human's call alone; the agent does not propose
  or filter them.
- Before any variant runs, the human also writes a **reference list**: the
  decisions they think the task leaves open. The engine refuses to start a
  task without it and never shows it to any agent.
- For each task, record the starting commit. Every variant starts from that
  commit, in its own worktree.

## Clean sessions

- Each variant on each task runs in a new agent session. No session sees
  another variant's questions, answers or code.
- Only that variant's skill is installed in the session (G: grill-me and
  grilling; R: rsdd; K: none, the brief is the prompt). No project or user
  memory, `CLAUDE.md` or other instructions that mention RSDD, grill-me or
  this evaluation are loaded.
- Within R, A, B and the orchestrator use clean subagent contexts, as
  `SKILL.md` already requires.

## Order

The human answers all three variants for each task, so whichever runs first
can teach the human about the task. The order rotates, and each variant
comes first, second and third about equally often. A task takes the row for
its index in the evaluation root (decisions 7, 20):

| Task | 1st | 2nd | 3rd |
|---|---|---|---|
| T1 | G | R | K |
| T2 | R | K | G |
| T3 | K | G | R |
| T4 | G | K | R |
| T5 | R | G | K |

## Human time

Not a measure for now. The engine keeps session timestamps in the raw run
files, but the report does not compute human time.

## Blind rating

### 1. Normalise

A separate LLM session per question rewrites every question from every
variant with `eval/prompts/normalize.md`. It sees one question and the task
text, and is not told which variant asked it. The uniform form (decision 2):

- **Decision**: what has to be decided, in one or two plain sentences;
- **Options**: the concrete options, as neutral short phrases;
- **Risk**: what goes wrong if it is decided wrongly, in one sentence. If the
  original states no risk, the normaliser writes one (decision 6).

The normaliser removes file names, line numbers, identifiers, any wording
that shows code exists, recommendations and any marker of the current or
suggested option. Grill-me transcripts are first split into single questions
by an LLM step; only text questions count (decisions 1, 11).

### 2. Group

A blind LLM session proposes groups of questions that ask about the same
decision, using the grouping instructions of
[`eval/normalizer-brief.md`](../eval/normalizer-brief.md). The human may edit
the proposal, which shows opaque ids only, or accept it unreviewed (decisions
3, 15). A merged group gets one neutral wording written for all its members
(decision 16).

### 3. Shuffle

All blind questions are shuffled with a recorded seed and numbered. The key
that maps each number back to its source questions stays in a sealed file the
human does not open until marks are locked.

### 4. Mark

The human marks each blind question **important** or **not important**,
using the definition from the README: a mistake in it would noticeably affect
users, data, security or architecture, and would be expensive to fix or easy
to miss. The engine never marks for the human.

Marking starts **at least 24 hours after** the human's last answer in the
task, checked when `mark` starts and at `mark --lock` (decision 17). If a
second person is available, they should answer during the runs and the first
person should mark.

### 5. Lock and unblind

`mark --lock` records the hash of the marks. Only then are the key and the
reference list opened to the scoring steps.

## Metrics

**Primary**, from the marks alone:

- **Asked**: distinct blind questions that contain at least one of the
  variant's questions (decision 5).
- **Important**: those marked important.
- **Share important**: important / asked.

**Secondary**, against the reference list. An LLM step proposes matches
between reference items and the blind questions, each with a type (`full` /
`partial`), a reading (`strict` / `lenient`) and a reason (decision 18). The
human corrects the proposal. Per variant: reference items covered, and
important questions not on the list, with a sensitivity note for the lenient
reading.

**Silent decisions.** For each reference item RSDD did not ask about, an LLM
step proposes whether its code decided it silently, partly or not at all,
with `path:line` evidence. The human corrects the proposal.

Results are reported per task and summed over tasks, with raw counts, not
percentages alone.

## Hypothesis criteria

These are the criteria from the README's plan, made precise. Both must hold:

1. **Precision.** RSDD's mean *share important* is at least 0.6 (the plan's
   "3 of 5", which still applies when RSDD asks fewer than 5). It is reported
   as "open" until all 5 tasks have a report (decision 19).
2. **Coverage over grill-me.** On at least 3 of the 5 tasks, RSDD finds at
   least one important decision that G missed.

Reading R against K:

- **R beats K** on important questions or coverage: asking after the code adds something
  beyond the filtering rules.
- **R ≈ K**: most of the gain comes from the importance rules and the limit,
  not from code-first. This is still a useful result, and the README must
  report it as such.

## Known limits

- **The primary measure is pooled from the questions asked.** An important
  decision that no variant raised is invisible to it; the reference list
  only partly offsets this.
- **One human and five tasks** give no statistical power. The result is a
  signal for whether to go on, not proof.
- **The same model** generates the questions and normalises them.
- **G produces more questions** by design, so its *important* count and coverage have an edge
  and its precision a handicap. Both are reported, never only one.

## Data handling

The tasks come from the human's repositories, which may be private. Raw run
data (task texts, diffs, questions, answers, keys, timestamps) stays outside
this public repository. What is committed is the frozen setup and an
anonymised summary table, with nothing from private code.

## Out of scope for now

Human time, synthetic tasks, HumanEval+ / MBPP+, multiple runs per task, and
a dynamic question limit.
