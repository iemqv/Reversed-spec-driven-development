# Decisions

Choices for the evaluation engine (`docs/engine-design.md`) that the task left
open, confirmed by the human in the RSDD review of the design note.

## 1. What counts as one grill-me question

**Decision:** how a grill-me transcript is split into the questions that are
counted.

**Answer:** an LLM step (`extract-grill`) splits every assistant turn that was
followed by a human reply into single questions. The split is not reviewed by
the human.

**Consequence:** collecting grill is fully automatic, but the grill variant's
"asked" count depends on how the model splits turns. This is a threat to
validity for the grill numbers.

## 2. Blind format

**Decision:** which parts each blind question shows the human.

**Answer:** Decision, Options and Risk. The rewrite uses an engine prompt,
`eval/prompts/normalize.md`, because the frozen `eval/normalizer-brief.md`
removes risk text. The frozen brief is not changed and is still used for
grouping.

**Consequence:** the human gets the most context when marking. The blind
format differs from the one in `docs/evaluation.md` (Decision and Options)
and from task 1, which showed Decision and Risk without Options; reports state
this as a threat to validity.
When an original question states no risk, the normaliser writes one, so every
entry has the same form.

## 3. Who confirms duplicate merges

**Decision:** who confirms the normaliser's proposed groups of duplicate
questions.

**Answer:** the human edits `sealed/groups.json` before `blind publish`, or
accepts the proposal unreviewed with `--accept-proposal`.

**Consequence:** the groups file sits in `sealed/`, so a human who edits it
sees grouped question texts before marking. Accepting the proposal keeps the
human blind but leaves merges unchecked.

## 4. Agent CLI without read-deny rules

**Decision:** what happens when an agent CLI cannot deny reads of the
evaluation root and the other worktrees.

**Answer:** the run goes ahead; blindness relies on those paths never being
passed to the agent.

**Consequence:** with such a CLI, an agent could still read sealed files if it
found them on its own.

## 5. "Asked" for a variant

**Decision:** how a variant's "asked" count is computed.

**Answer:** the number of distinct blind questions that contain at least one
of the variant's source questions. Repeats within a variant count once.

**Consequence:** a variant is not rewarded for asking the same thing twice,
and the count depends on the duplicate merges of decision 3.

## 6. Missing risk in a source question

**Decision:** what the blind Risk line shows when the original question states
no risk.

**Answer:** the normaliser writes a risk from the decision itself.

**Consequence:** every blind entry has the same three parts, so a missing risk
does not reveal the method (grill-me questions often state none). The Risk
line of such entries is written by the model, not taken from the original.

## Step 2: isolation and the run step

Choices left open by step 2 (worktrees and the run step for one variant),
confirmed by the human in the RSDD review of that step.

## 7. Task index

**Decision:** how a new task gets its index, and so its variant order.

**Answer:** the next free index in this evaluation root. A fresh root restarts
at 1.

**Consequence:** the variant order alternates within one evaluation root. Tasks
spread over several roots do not continue each other's order.

## 8. Failed or interrupted variant run

**Decision:** what happens after a variant run fails or is interrupted.

**Answer:** `run <task-id> <variant> --retry` runs it again as a new recorded
attempt. The old attempt's raw files are kept in their own directory. The
report counts the retry as a threat to validity.

**Consequence:** each attempt lives in `runs/<variant>/<NNN>/` (`raw/` and
`run.json`), not directly in `runs/<variant>/` as the design note shows, and
`task.json` lists every attempt; the latest one is the variant's result. A
failed or interrupted variant stays next in the recorded order until a retry
finishes, and a finished variant cannot be retried. A retry needs a clean
worktree at the base commit, as the first attempt does.

## 9. Tool permissions of agent sessions

**Decision:** which tools the headless agent sessions may use.

**Answer:** the agent CLI's headless defaults. Tools the CLI refuses are not
recorded.

**Consequence:** no extra permissions are granted beyond the read-deny rules,
so a session may be unable to do something it tried. `run.json` does not list
refused tools; they show only in the raw session output, if the CLI writes
them there.

## 10. Agent CLI version changed since freeze

**Decision:** what `run` does when the agent CLI's version differs from the
one in `freeze.json`.

**Answer:** `run` refuses until the frozen version is restored.

**Consequence:** all variants of all tasks run on the same CLI version. An
automatic CLI update blocks the evaluation until it is rolled back.

## Step 3, part 1: grill and rsdd variants, collect and the pi adapter

Choices left open by the first part of step 3 (the `grill` and `rsdd`
variants, `collect` for all three variants and the `pi` agent adapter),
confirmed by the human in the RSDD review of that step.

## 11. Grill questions asked through a question tool

**Decision:** whether grill questions that the agent asks through a structured
question tool (AskUserQuestion or pi's equivalent) are counted.

**Answer:** only text questions count; questions asked through tool calls are
left out.

**Consequence:** the transcript keeps only text blocks, so tool calls and the
tool results that carry the human's answers never reach `extract-grill`. If a
session asks through the tool, the grill variant's "asked" count is lower than
the number of questions the human answered.

## 12. When an interactive grill session is finished

**Decision:** when `run <task> grill` counts as done.

**Answer:** once the session's transcript exists, it is done. A partial
interview is final and cannot be retried.

**Consequence:** the exit code of the interactive session is ignored; only a
missing transcript fails the run. A human who quits early ends the grill
variant with the questions asked so far, and decision 8's `--retry` does not
apply because the run is done.

## 13. Control or rsdd output without readable questions

**Decision:** what happens when a control or rsdd run finishes but its output
has no readable questions.

**Answer:** the run stays done and `collect` refuses. The task is blocked until
someone fixes it by hand.

**Consequence:** such a run cannot be retried (decision 8), and the engine
offers no way past it; the next steps of the task wait until the problem is
fixed outside the engine.

## 14. Control or rsdd output with more than 5 questions

**Decision:** how questions beyond the limit of 5 are counted.

**Answer:** all of them count. The violation is recorded, but the score
includes the extras.

**Consequence:** `run` records the violation in `run.json` (for rsdd, after the
reviewer was sent back once and still asked too many), and `collect` takes
every question. A variant that breaks the limit can score more questions than
one that keeps to it.

## Step 3, part 2: blinding and marking

Choices left open by the second part of step 3 (`blind normalize`,
`blind group`, `blind publish`, `mark` and `mark --lock`), confirmed by the
human in the RSDD review of that step.

## 15. The groups file the human edits

**Decision:** what the groups file that the human may edit before marking
shows, and how the report treats a reviewed grouping.

**Answer:** the editable file shows opaque ids only. The mapping from opaque
ids to source questions stays in a separate sealed file, the engine translates
the ids at `blind publish`, and the report notes that the human saw the group
texts.

**Consequence:** `blind group` writes `sealed/groups.proposed.json` with
opaque ids, the neutral texts and the groups, and `sealed/opaque-ids.json`
with the mapping. The human copies the proposal to `sealed/groups.json` and
must not open `sealed/opaque-ids.json`. Every `blind group` attempt draws new
opaque ids, so `blind publish` refuses a groups file made from an older
proposal. Groups in the proposal are ordered by opaque id, not by variant.
`sealed/blind.json` records `groups_from: human` and `sealed/notes.md` states
that the human saw the grouped texts; the report flags it from there.

## 16. Wording of a blind question that merges several source questions

**Decision:** what the rater sees for a blind question that merges several
source questions.

**Answer:** a neutral wording written for the whole group, which is fair to
all members. This adds an LLM step.

**Consequence:** `blind publish` runs the LLM step `merge`
(`eval/prompts/merge.md`) once per merged group, in a fresh session that sees
the task text and the members' normalised texts without ids. Finished
wordings are reused when `blind publish` is run again, `--rerun` writes them
anew, and nothing is published until every merged group has a wording. A
blind question with one source question still shows that question's rewrite.
A groups file can no longer choose a representative wording. The new prompt
is a frozen file, so an evaluation root frozen before this step must be
frozen again.

## 17. Marks written into `marks.md` by hand before the 24-hour wait

**Decision:** what happens to marks that the human writes into `marks.md` by
hand before 24 hours have passed since the last recorded answer.

**Answer:** the wait is checked only when the `mark` command starts and at
`mark --lock`. Hand edits before the wait are neither seen nor reported.

**Consequence:** the wait binds the `mark` command and the lock, not the
file. A human who fills in `marks.md` early and locks after the wait leaves
no trace of marking early.

## Step 3, part 3: matching, silent decisions, report, aggregate and import

Choices left open by the third part of step 3 (`match`, `silent`, `report`,
`aggregate`, `clean` and `import`), confirmed by the human in the RSDD review
of that step.

## 18. What `match` compares the reference list against

**Decision:** which questions the LLM step `match` compares with the
reference list.

**Answer:** the blind rewrites that the human marked. This departs from the
design note, which says the unblinded questions.

**Consequence:** the matcher cannot tell which variant asked what, so it
cannot favour one. Coverage depends on the wording of the blind rewrites, and
a detail lost in the rewrite can cost a match.

## 19. When the summary calls the precision criterion met or not met

**Decision:** when `aggregate` reports the precision criterion (RSDD's mean
important per question is at least 0.6) as met or not met.

**Answer:** it stays "open" until all 5 planned tasks have a report. The
current mean is still shown as the value.

**Consequence:** `summary.md` and `summary.json` show precision as "open"
while fewer than 5 tasks are summarised, whatever the mean so far, and an
aggregate over a subset of tasks stays "open" too. The coverage criterion is
unchanged: it is decided as soon as the count makes the outcome certain.

## 20. Where an imported hand-run task sits in the variant-order rotation

**Decision:** which slot of the variant-order table an imported hand-run task
(task 1) takes.

**Answer:** it takes the next table slot, the one for its index. The order it
really ran in is only noted, and later tasks follow the table unchanged.

**Consequence:** the manifest records the table order as `variant_order` and
the real order as `actual_order`, and the report notes the difference. If the
hand run's order differs from its slot, the rotation is not balanced over the
evaluation.

## Step 4: re-scoring task 1 from its raw files

Choices left open by step 4 (making `import` and `report` read the real
task-1 files), confirmed by the human in the RSDD review of that step.

## 21. How free-text marks in an imported `marks.md` are read

**Decision:** how `import` reads a mark line written in free text, in English
or Russian.

**Answer:** the mark is inferred from clean lines (`important`, `not
important`, `unimportant`, `важный`, `неважный`, `не важно` and similar).
A line with extra modifiers (for example "not very important", "не очень
важно") or with words of both kinds is refused: the import stops and names
the line.

**Consequence:** a mark phrase must stand alone between separators, and a
negation anywhere else on a numbered line makes it unclear. The human fixes
the line by hand; the tool never guesses a mark.

## 22. `--base` given to `import` without `--repo`

**Decision:** what `import` records when `--base` is given but no repository.

**Answer:** a full 40-hex hash is trusted as the base commit. Anything else
is dropped and kept only as `base_rev`.

**Consequence:** the report shows the base commit of an imported task without
the repository being present. The hash is not checked against any
repository, so a wrong full hash is recorded as given.

## 23. Test fixtures for import and report

**Decision:** what data the engine's tests use.

**Answer:** anonymised data. Every fixture that resembled the human's project
is replaced with a clearly unrelated made-up domain and a made-up model name.
This applies to all engine tests, including those written
before this step.

**Consequence:** the tests use made-up stories and the model name `model-k9`. Nothing from the raw
task-1 files appears in the repository; the task-1 re-score is checked by
hand, outside the tests.

## 24. Source question count when a source question is repeated

**Decision:** how a source question that appears twice (grill 1 and its
interactive repeat) counts in the report's "N source questions became M
blind questions" sentence.

**Answer:** each occurrence counts (15 for task 1). The key keeps both
occurrences. "Asked" still counts distinct blind questions, so the repeat
counts once there.

**Consequence:** the derived `sealed/key.json` may list a source question
twice under one blind question, and scoring accepts that. A source question
under two different blind questions is still an error.

## Reviewer v2, stage 1: the two-layer reviewer

Choices the reviewer v2 task left open. Made by the agent, pending the
human's review of stage 1.

## 25. How v1 stays recoverable

**Decision:** where the v1 reviewer brief lives once v2 replaces it.

**Answer:** v2 is developed on the branch `reviewer-v2`. v1 stays at commit
`579f319` on `main`, which the frozen evaluation records, and the local tag
`rsdd-reviewer-v1` points at that commit. No copy of v1 is kept in the
working tree.

**Consequence:** `git show rsdd-reviewer-v1:skills/rsdd/agents/reviewer.md`
gives v1 byte for byte, so its sha256 still matches `freeze.json`. The offline
check of stage 2 reads v1 the same way. The tag is local until pushed.

## 26. The core statements are part of the output

**Decision:** whether the layer 1 statements stay in the reviewer's head or
are written out.

**Answer:** written out, in a new last section `## Core of the change`, one
line per statement with its status: required (with the task's words), open
and asked, open and noticed, or open and dropped (with the reason).

**Consequence:** the core step can be audited, and a reviewer cannot skip it
silently. The section comes after `## Noticed, not asked`, so the engine's
parser and the orchestrator's checks in `SKILL.md` are unaffected; `SKILL.md`
is not changed. The output is longer. Stage 2 matching does not read this
section: it counts only questions and "Noticed, not asked", as the task says.

## 27. What a "documented project rule" is

**Decision:** which sources may exempt a decision under the new default rule.

**Answer:** the task itself, or a written rule in the repository: a spec,
README, contributing guide, or a comment that states the rule. Code that does
the same thing elsewhere is evidence, not an exemption.

**Consequence:** "follows the existing list or behaviour" no longer drops a
candidate on its own. The house-pattern exemption is kept but narrowed to how
code is written (layering, error types, helpers, placement), not what the
feature does.

## 28. The v1 "expected default" drop rule

**Decision:** what happens to v1's rule that dropped a choice matching the
default most people would expect, when cheap to change.

**Answer:** removed, and replaced by a rule that the importance test judges
consequences, not likelihood. A choice is dropped only when a wrong answer
would be cheap and visible. The test itself is unchanged.

**Consequence:** this follows the task's "a reasonable default is still a
decision". The v1 calibration case "email is free at once" (from a made-up
notes service, not an evaluation task) is still
expected to be dropped, by the cheap-and-visible part of the test; this is
not re-checked.

## 29. Where the "Noticed, not asked" list puts dropped core items

**Decision:** how the 5-line "Noticed, not asked" list is filled now that
more candidates exist.

**Answer:** the limit stays at 5. Order: survivors that did not fit the
question limit, then the most important dropped candidates with the reason,
then obvious bugs.

**Consequence:** the full list of dropped core statements is in
`## Core of the change`, not in "Noticed, not asked".

## Reviewer v2, stage 2: offline check on stored diffs

Choices the stage 2 task left open. Made by the agent; the model was
confirmed by the human.

## 30. Where the offline check lives

**Decision:** whether the offline check is a script or part of the engine.

**Answer:** a subcommand, `rsdd-eval offline`, in `engine/src/offline.rs`.
It reuses the agent adapters, `execute_session`, the reviewer output checks
and send-back prompt of the rsdd variant, the reference parser, and
`eval/prompts/match.md` with its parser. It needs no evaluation root and no
`freeze.json`: the output directory records its own setup in `offline.json`
(model, effort, agent CLI and version, sha256 of each reviewer brief and of
the matching prompt) and refuses to continue under another setup.
`execute_session` now takes the model and effort instead of the whole
freeze; behaviour of the other commands is unchanged.

**Consequence:** the frozen evaluation and its files are untouched. Results
of one output directory always come from one setup.

## 31. Model for the offline check

**Decision:** which model and effort the offline reviewer and matcher use.

**Answer:** `claude-opus-5-5`, effort `high`, as in the evaluation
(confirmed by the human; the evaluation's `freeze.json` is not on this
machine). The agent CLI version may differ from the evaluation's.

## 32. What the reviewer is told about the missing repository

**Decision:** what replaces `{{REPO_DIR}}` when the repository is absent.

**Answer:** the same sentence for every version: the repository is not on
this machine; work from the task and the diff only and do not look for it
elsewhere. The session's file access is limited to its staging directory;
the output directory, the RSDD repository, the inputs and the reference
directory are denied. Staging paths are opaque hashes, so no path names the
reviewer version.

**Consequence:** v1 ran with repository access in the evaluation and runs
without it here, so offline v1 numbers need not reproduce the evaluation's.
The comparison of interest is v1 against v2 under the same conditions.

## 33. What the matcher sees

**Decision:** how the reviewer's questions and its "Noticed, not asked"
lines are given to the matcher.

**Answer:** one numbered list per reviewer run: the questions first, each
as its whole block (title, Now, Risk, Question, Options), then the noticed
lines. The matcher is told neither the version nor which entries are
questions. v2's "Core of the change" section is not given. The matcher is
the frozen `match.md`, one fresh session per reviewer run; an invalid output
is retried once in a new session, automatically.

**Consequence:** a question carries more text than a one-line noticed
entry, so it may match more easily. This favours questions in both versions
alike. Matches are proposals that no human corrects, unlike in the
evaluation.

## 34. What is counted

**Decision:** how matches turn into the per-task numbers.

**Answer:** as `rsdd-eval report` counts coverage: an item is raised as a
question if any question matches it, full or partial; it is only noticed
if no question matches it but a noticed line does; otherwise it is absent.
The strict reading uses strict matches only; the lenient reading uses all.
"Questions off the list" (questions that match no item) is the noise
measure. Each cell gives the mean over runs and the range.

## 35. Runs

**Decision:** order and parallelism of the 30 reviewer runs.

**Answer:** interleaved (run 1 of every task and version, then run 2, then
run 3) and run in parallel (`--jobs`). An output that breaks the format is
sent back once, as `SKILL.md` does. A run that fails is set aside and run
again on the next invocation; finished runs are kept.

## Reviewer v2.1: changes made after seeing the reference lists

## 36. Tasks 1–5 are now a tuning set

**Decision:** what the five evaluation tasks are after stage 2.

**Answer:** a tuning set. The stage 2 results were analysed item by item
against the human's reference lists, and the changes in decision 37 were
made after that analysis. Any later result on tasks 1–5, offline or not,
shows only whether the reviewer does what the changes intended. It is not
evidence that RSDD works, and it must not be reported as such. Evidence has
to come from tasks the reviewer was not tuned on.

**Consequence:** reports on tasks 1–5 must say that they are tuning data. No
text from the reference lists or the private tasks is copied into this
repository; the item-level analysis stays outside it.

## 37. Reviewer v2.1

**Decision:** what changed in `skills/rsdd/agents/reviewer.md` after the
stage 2 analysis.

**Answer:** four changes, all made after seeing the reference lists (decision
36):

- **Cost principle.** The importance test judges cost by consequences, not
  by the likelihood of the chosen option or the size of the code change:
  "expensive to fix" includes undoing what the wrong choice has already done
  when the human notices it, and "easy to miss" means not noticed in normal
  use without looking for it.
- **Question limit.** At most 5, not a target. Core decisions that pass the
  test fill it; a peripheral decision becomes a question only for a data
  loss, corruption, security or privacy risk; other peripheral survivors go
  to "Noticed, not asked". This replaces the v2 rule that filled the limit
  with any survivor.
- **Documentation is periphery.** Documentation, help text, changelogs and
  message wording are peripheral unless the task is about them.
- **Decision, not mechanic.** A new section, worded by the human: ask about
  the choice in the diff that made a mechanic necessary, merge questions that
  come from one choice, and go no higher than choices the diff makes (no
  general architecture or process questions). The method gains a step for it.

The question format, the 5-question cap, clean context and the rest of v2
are unchanged. The neutral example is unchanged; no example from the
evaluation tasks was added.

**Consequence:** the brief stage 2 ran as v2 (sha256 `04a07bf896f7…`) was
never committed. Its text is recoverable from the rendered prompts in the
stage 2 output directory, where only the placeholders are substituted. v1
stays at the tag `rsdd-reviewer-v1`. The next offline run needs a new output
directory and waits for the human's marks and threshold (decision 38).

## 38. Marking the stage 2 questions with no strict match

**Decision:** how the questions with no strict reference match (the "noise"
measure) are judged before the next run.

**Answer:** the human marks them. All such questions of v1 and v2 from stage 2
(55) are merged where they ask the same decision (24 entries), shuffled
within each task, shown without the version, and given in Russian with one
group's options. The human marks each as useful, useless, or asking next to
the needed decision. The key from entries to source questions is a separate
file. Both files stay outside the repository.

**Consequence:** a merged entry's mark applies to all its source questions,
in both versions. The wording and options of a merged entry come from one of
its sources, translated where needed, so the human judges the decision, not
the exact wording each version used. No offline run starts until the marks
are back and the human confirms the pass threshold.

## 39. Pass threshold for reviewer v2.1 (confirmed by the human)

**Decision:** when the offline run of v2.1 counts as a pass.

**Answer:** v2.1 runs alone, under the stage 2 conditions (task text and diff
only, 3 runs per task, `claude-opus-5-5`, effort `high`), in a new output
directory, and is compared with the stage 2 numbers of v1 and v2. Totals are
summed over the five tasks; "mean" is over the 3 runs.

1. Reference items raised as questions, strict reading: mean at least 6.5 of
   16, and at least 6 in every run.
2. Useless questions: at most 5 per run, by the human's blind marks.
3. "Next to the needed decision" questions: reported only, expected below
   v2's 2.3; not a pass condition.
4. Questions matching the reference strictly plus questions marked useful
   outside it: if this is below v2's 10.0 per run, the threshold is not
   counted as passed automatically. The useful questions v2 asked and v2.1
   did not are shown to the human, who decides.

Pass means 1 and 2 hold and 4 does not block.

**How marks are obtained:** a mark from the stage 2 marking carries over only
when a new question asks about the same decision; every doubtful case goes to
the human with the new questions, blind. A table of carried-over marks is
kept with the results. The human marks before seeing any totals or the
comparison with this threshold. `reviewer.md` is not changed after the run
until the human decides.

**Consequence:** the decision depends on the human's marks, not on the
matcher alone. All of this is tuning on tasks 1–5 (decision 36).

## 40. Reviewer v2.1 did not pass; v2 is back in the working tree

**Decision:** what follows from the v2.1 run under the threshold of
decision 39.

**Answer:** v2.1 did not pass. Reference items raised strictly: mean 6.0
(6 in every run) against the required 6.5. Useless questions: 3.3 per run,
within the limit of 5. Strict matches plus useful questions: 7.3 against
v2's 10.0. The threshold was not changed after the run. `reviewer.md` is
restored to v2 (sha256 `04a07bf896f7…`), on the coordinator's
recommendation; the human let the work go on with it and has not yet
confirmed it as the final choice.

**Consequence:** decision 37 describes a version that is no longer in the
tree. Its text (sha256 `27fd3fffea41…`) is kept outside the repository. The
share of useful questions is about 60% in v1, v2 and v2.1 alike: the prompt
changes moved the number of questions more than their precision.

## 41. Diagnostic: open decisions from the task text alone

**Decision:** how to test whether the reviewer misses decisions because the
diff gives it the author's framing.

**Answer:** a fresh agent sees only the task text and lists up to 10 open
decisions, most important first. Five tasks, 3 runs each,
`claude-opus-5-5`, effort `high`, matched with the unchanged `match.md`. The
prompt is written by an agent that has not seen the reference lists or the
earlier results.

**Pass threshold, set before the run:** of the 9 reference items that no
reviewer version raised as a question under the strict reading, at least 3
are found strictly in at least 2 of 3 runs. By the same measure, counting
questions and "Noticed, not asked" lines together, v1, v2 and v2.1 each
score 0 of 9, with 7 to 8 entries per task.

**Consequence:** if it passes, a second pass that checks how the code settled
such decisions is worth designing. If not, the idea is dropped and v2 goes on
to fresh data. Passing says that the items can be seen from the task text,
not that the longer list is precise. This is still tuning data (decision 36).

## 42. Result of the task-only diagnostic

**Decision:** what the run under the threshold of decision 41 showed.

**Answer:** passed. 4 of the 9 items were found strictly in at least 2 of 3
runs (3 required). Because some of these matches were partial, a separate
agent judged again, blind to the source and to the first reading, every
question the matcher had paired with the 9 items, from this run and from v1,
v2 and v2.1 (84 pairs). By that check the same 4 items hold, each in 3 of 3
runs; v1, v2 and v2.1 still have none in 2 or more runs. Over all 16 items the
matcher's strict mean is 10.0, or 8.0 counting only the first 5 entries of
each list, against 5.3 for v2's questions.

**Consequence:** these decisions can be seen from the task text and the
reviewers did not ask about them. The run does not show that the diff is the
cause: the prompt and the length limit differ too. The list is long (about 38
entries over the five tasks, 28 matching no item strictly), and the usefulness
of those entries has not been marked. The command is
`rsdd-eval offline-task-only`, with the prompt
`eval/prompts/open-decisions.md`. Because `freeze` covers `eval/prompts/`, an
evaluation root frozen earlier must be continued from its own commit.

## 43. Two-pass reviewer: design and offline threshold

**Decision:** what is built on the result of decision 42, and when it counts
as working on the stored tasks.

**Answer:** pass 1 lists open decisions from the task text alone. Pass 2, a
fresh agent, gets that list, the task and the diff, finds what the code chose
for each decision, adds decisions visible only in the diff, and asks at most 5
questions. The offline check reuses the lists of decision 42: five tasks, 3
runs each, `claude-opus-5-5`, effort `high`, unchanged `match.md`. There is no
human marking in this check (agreed with the human), so usefulness outside the
reference lists is not measured.

**Threshold, set before the run.** Pass means both hold, summed over the five
tasks and averaged over the runs:

1. Reference items raised as questions, strict reading: at least 8.0 of 16.
   This is what the first 5 entries of the pass 1 lists reach without looking
   at the code, and v2's questions reach 5.3.
2. Questions asked: at most 20 per run (v2 asked 17.0; the limit allows 25).

**Consequence:** if it passes, the two-pass reviewer is the RSDD variant in
the synthetic pilot. If not, v2 is, and the human is told. Tasks 1–5 remain
tuning data (decision 36).

## 44. Evidence comes from synthetic projects first

**Decision:** which fresh data RSDD is compared on.

**Answer:** synthetic projects with a hidden statement of intent, written
before the tasks. A simulated owner answers from it, and hidden tests check
the final code against it. Variants: code without questions, control, SDD
(interview, spec, implementation, using grill-me) and RSDD. Hidden
requirements are classed by where they become visible: the task text, the
repository, or only the written code; results are reported per class. The
project author, the variants and the judge are separate agents. One pilot
project is used to debug the process and does not count as evidence. The
variants and the threshold are frozen before the main projects are run.

**Consequence:** the process can run without the human, and it measures the
final code, not only the questions. The main risk is that a model plants gaps
that a model finds easily, so a few real tasks are still needed later as
confirmation.

## 45. The two-pass reviewer did not pass; v2 goes into the pilot

**Decision:** what follows from the run under the threshold of decision 43.

**Answer:** not passed. Reference items raised as questions, strict: mean 6.0
(6 in every run) against the required 8.0. Questions asked: mean 13.3 (13 to
14), within the limit of 20. As set before the run, RSDD in the synthetic
pilot uses reviewer v2. The threshold and the brief are not changed.

**What the accounting shows:** most items that pass 1 had found and pass 2 did
not ask about were dropped on purpose, as already settled by the task or as
failing the importance test once the code's choice was known. So the loss is
not only in noticing decisions but in judging them after seeing the code. This
explains these runs; it has not been tested separately.

**Consequence:** the pass 2 brief and `rsdd-eval offline-two-pass` are kept as
a recorded experiment and are not wired into the skill. No further tuning on
tasks 1–5: they have been used for v2, v2.1 and this design already.

## 46. Import fixtures are replaced by an unrelated story

**Decision:** what story the fixtures of `engine/tests/import.rs` tell.

**Answer:** a new made-up one, a sleep timer in a podcast player (decided by
the human). What the tests check stays the same.

**Consequence:** this replaces the description of the import fixtures in
decision 23.

## 47. Synthetic pilot: result

**Decision:** what the pilot of decision 44 showed. It debugs the process and
is not evidence (one project, 3 tasks, 1 run, a model as the owner).

**Answer:** the process works end to end. Hidden requirements passed, of 17:
code without questions 4, RSDD (reviewer v2) 15, control 16, SDD 17. All
final repositories pass the basic and the visible tests, and the audit flagged
no session. Cost: 18.24 USD in total.

- RSDD's two misses are both of the class that only the written code shows,
  where it was expected to be strongest. In one the reviewer saw the behaviour
  and dropped it as visible and cheap; in the other it took the behaviour as
  required by the task. Control and SDD asked about both.
- The report's question count is wrong for SDD: grill-me words its decisions
  so that "yes" accepts them, and the owner classed 50 of them as
  confirmations. All 67 went to the human, against 14 for RSDD and 13 for
  control. The main run must count every item put to the human.
- The tasks are too easy to separate the methods: three variants are near the
  ceiling, and 4 to 6 non-trivial requirements fit into 5 questions.

**Setup choices made during the smoke runs:** coders are told which tools they
can use, with no wider permissions; when asked to confirm a summary, the owner
corrects only what says the opposite of the intent and does not point out
omissions, which may understate SDD.

**Consequence:** before the main run the tasks need more hidden requirements,
and the counting of SDD's questions must be fixed. The main run waits for the
human's decision.
