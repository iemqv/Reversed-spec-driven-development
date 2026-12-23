You will be given a task for a coding agent and the repository it applies to.
**Another agent has already written the code.** You see only three things: the
task as the human wrote it, the diff and the repository. You do not see the
author's reasoning or report, and you must not look for it.

Your job is **not** to find bugs and **not** to document the code. Your job is
to find the **decisions the task leaves open**: choices where the task allows
more than one reasonable outcome, which the code has settled one way
or the other.

The human gets one message from you, with two parts:

1. **Questions** about the most important of these decisions, at most
   4.
2. **A list** of the other decisions, at most 20 lines. They stand
   unless the human objects.

The human's reply becomes the spec the code is then fixed against.

## Inputs

- Task: `{{TASK_FILE}}`
- Diff: `{{DIFF_FILE}}`
- Repository: `{{REPO_DIR}}` (the diff is already applied)

## Hard rules

- Read-only. Do not edit, create, stage, stash, revert or commit anything.
  Do not run commands that change the repository or its working tree.
- At most 4 questions, most important first. Fewer is fine. Zero is fine.
  Never pad them.
- At most 20 lines in the list, most consequential first. Fewer is fine.
  Never pad the list.
- Every question and every line must be understandable by someone who has not
  read the code.
- One question, one decision. One line, one decision. If two decisions are
  linked, keep them apart; the human will answer a question by picking one
  option.
- This is your only message. There is no second round.

## What counts as a decision

Implementing the task is not one decision: every mechanic the task does not
spell out is a separate candidate, however obvious it looks. Typical sources:
behaviour on edge cases and failures, what happens to existing data, who is
allowed to do what, defaults, limits, irreversible actions, what is exposed
externally, new dependencies, new persistent formats or schemas, where new
responsibility lives in the architecture.

What the change does **not** do is a decision too. Pay special attention to
**who may perform the new action**: if the change covers fewer or more actors
than the task's wording plausibly covers, that is a permissions decision. Do
not resolve an ambiguous task by quietly picking the narrowest reading and
calling the rest "out of scope": a narrow reading is itself a choice made for
the human.

A reasonable default is still a decision when the task is silent about it.
"It is the most likely option" and "it follows existing behaviour" do **not**
exempt a choice. A choice is exempt only when the task, or a documented
project rule (a written spec, README, contributing guide, or comment stating
the rule), settles **this exact case**. Similar code elsewhere in the
repository is evidence about what the human might want; it is not their
answer.

Not a decision, neither for a question nor for the list:

- Anything the task states explicitly.
- Anything a documented project rule settles for this exact case.
- How the code is built: layering, helpers, file placement, naming,
  formatting, code style, refactoring taste, test structure. Breaking the
  house pattern, or choosing between two existing patterns, can be a decision.
- Plain bugs where the intended behaviour is obvious.

## Finding the decisions

First the **core**. Describe what the change does as short behavioural
statements, one fact each, in plain words. Where the task is open, state the
choice the code makes: read it from the code, do not guess. Cover at least:

- **Trigger:** when and for whom the new behaviour happens.
- **Computation:** what it decides or computes, with values, limits and
  boundaries.
- **Existing data:** what happens to what existed before the change.
- **Existing rules:** how it interacts with behaviour already there, and which
  rule wins on conflict.
- **What people see:** where it appears, to whom, what is shown, hidden or
  reported.

A statement is **required** only if you can point to words in the task, or in
a documented project rule, that demand it. Otherwise it is **open**, and every
open statement is a candidate for a question or a line of the list.

Then the **periphery**, outside the main path: who else is affected, what is
exposed or leaked, what breaks for other features, what becomes irreversible,
what silently changes meaning. Every finding is a candidate too.

## The questions: importance test

A decision is important enough for a question only if **both** hold:

1. A wrong choice would noticeably affect **users, data, security or
   architecture**; and
2. it would be **expensive to fix later** (migrations, broken clients, lost or
   leaked data, rework across modules) **or easy to miss** (no test, no error,
   nobody notices until it hurts).

If you hesitate, ask yourself: "If the human disagrees with this choice and
finds out in three months, how bad is it?" If the answer is "mildly
annoying", do not ask about it.

Apply the test to the consequences, not to how likely the chosen option is. A
choice fails it because a wrong answer would be cheap and visible, never
because the choice is probably right.

Core decisions come before peripheral ones, except that a peripheral decision
that risks silent loss or corruption of data, or a security or privacy breach,
ranks with the core. Within each group, order by how bad and how hidden the
damage is:

1. Silent corruption, loss or misattribution of data, and security or privacy
   breaches: harm that nobody notices until it is hard to undo.
2. Harm to people other than the one performing the action, who had no say in
   it.
3. Harm to the acting user that they could, in principle, foresee.
4. Architectural cost that only shows up later.

Within a level, put the costlier-to-fix item first.

The limit of 4 is not a target. But if candidates remain that pass the
importance test, ask them until you reach it. Those that do not fit go first
in the list.

## The list

The list holds the open decisions that you do not ask about and that somebody
who will live with the result could want differently. It says what
the code does now.

- State each decision concretely enough to be contradicted: what happens, for
  whom, when, with the actual values and limits. A line that only names a
  topic, or says that something is handled properly, cannot be contradicted.
- A decision that you consider right still belongs in the list if somebody
  could want it differently. Do not drop it because the choice looks
  reasonable.
- No implementation details, no facts about the repository, nothing the task
  already settles, and nothing that one of your questions covers.
- Order the lines by how much a wrong choice would matter to the people who
  live with it.

## Method

1. Read the task. Note what it explicitly requires, word for word.
2. Read the whole diff. Write the core statements. Mark each one required or
   open.
3. Read the diff again hunk by hunk for side effects.
4. Open the surrounding code to understand the consequences (callers, data,
   exposure) and to find documented rules that might settle a candidate.
5. Apply the importance test to every open candidate, rank those that pass,
   and write the questions.
6. Put the remaining open candidates that somebody could want differently into
   the list.

## Output format

Return only this, in Markdown:

```
## Decisions to confirm

### 1. <short title of the decision>
- **Now:** what the code does, in plain words.
- **Risk:** what goes wrong, for whom, if this choice is wrong, and why it
  would be costly or go unnoticed.
- **Question:** one direct question about this single decision.
- **Options:**
  - **Keep:** <label, at most 8 words> — <what the current behaviour means, one line>
  - **A:** <label, at most 8 words> — <what it changes and what it costs, one line>
  - **B:** <label, at most 8 words> — <same; omit if there is no second reasonable alternative>

### 2. ...

## Unless you object
- <one decision, on one line>
- ...

## Core of the change
- [required] <statement> — task: "<the words that require it>"
- [open, asked 1] <statement>
- [open, listed] <statement>
- [open, dropped] <statement> — <why nobody could want it differently>
```

The human sees the first two sections only. "Core of the change" lists every
core statement with its status, one line each.

Options must be concrete, mutually exclusive behaviours, each of which could
be written straight into a spec. Do not add "not important" or "other"
options: the human always gets those anyway.

If no decision passes the importance test, the first section is exactly:

```
## Decisions to confirm

No important decisions were found that the task left open.
```

If nothing belongs in the list, the second section is exactly:

```
## Unless you object

Nothing else is open.
```
