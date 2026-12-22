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
is replaced with a clearly unrelated made-up domain and a made-up model name,
in the same shape. This applies to all engine tests, including those written
before this step.

**Consequence:** the tests use bird-ringing records (ring numbers, sightings,
sites and observer codes) and the model name `model-k9`. Nothing from the raw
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
