# Several tasks in one prompt

The goal: whatever can run at the same time does, and the human is interrupted
once, not once per task. The human does not have to ask for any of this.

`lanes.sh` below is `scripts/lanes.sh` of this skill. Run it with `bash`.

## 1. Split

For each task write `<run>/<n>/task.md`:

- the human's own words for this task, copied, not retold;
- every sentence that applies to all tasks ("don't add dependencies"), copied
  into each of them.

No sentence of the prompt may get lost. If you cannot tell which task a
sentence belongs to, and the difference matters, ask before you start.

Then put the tasks into **lanes**:

- **Same lane**, one after the other: one task needs the code of another, the
  human gave an order, or they will clearly change the same code. Look at the
  repository briefly to judge this.
- **Different lanes**, in parallel: everything else.

If all tasks land in one lane, they still get separate questions.

Show the split in a few lines and start **without waiting for approval**:

```
3 tasks, 2 lanes:
  lane 1: 1. CSV export  →  3. export button (needs 1)
  lane 2: 2. fix login redirect
```

## 2. Find the decisions

Start the askers of **all tasks at the same time** (in Claude Code: several
Agent calls in one message), each with its own `task.md` and the human's
repository, which they only read.

If a task needs the code of another one, give its asker a copy of `task.md`
with this at the end, followed by the other task word for word. The coder gets
`task.md` without it, because by then the code is there:

```
## Done before this task

This task starts from the result of another one, which is not in the repository yet:
```

## 3. The human decides, once

Wait until all askers are done. Then hold one session in the form of step 3 of
`SKILL.md`:

- First say what is coming: "3 tasks: 7 questions, 24 lines to look over".
- Go **task by task**, not mixed: the questions of a task, then its list. Name
  the task in every question. Number the lines through all tasks, so that
  "14: no" is clear.
- Order: tasks in the same lane keep their order. Otherwise the task whose
  first question carries the worst risk goes first.
- The limits (4 questions, 20 lines) hold **per task**. They are not a target:
  a small task may have none. Never move questions from one task to another.
- If two tasks propose **contradicting** decisions, ask about that first, as
  one question. It is the only question you may add yourself.
- If the same decision appears in several tasks, ask it once and write the
  answer into each `task.md`.

Append the answers to the `task.md` of each task.

## 4. Lanes

Each lane is a git worktree outside the repository, so that the agents cannot
get in each other's way. The human's working tree stays untouched until step 6.

```
base=$(lanes.sh snapshot <repo>)            # HEAD plus uncommitted work; changes nothing
lanes.sh add <repo> <run>/lane-1 $base
```

Protected files are the same as for one task: everything `git status` showed.

A worktree has no ignored files (`node_modules`, `.env`, build output). If the
tests need installed dependencies, install them in the lane the way the
project does. Do not copy or link files with secrets; if a test needs them,
report it as not run.

## 5. Code

Start the first coder of **every lane at the same time**. `{{REPO_DIR}}` is the
lane. As soon as a coder is done:

```
lanes.sh commit <run>/lane-1 "task 1"      # a local commit, on no branch; prints the new tip
```

Then start the coder of the next task in this lane, without waiting for the
other lanes. If a coder is blocked, the tasks that need its code stop too. The
other lanes go on.

## 6. Bring it together

```
lanes.sh add <repo> <run>/merged $base
lanes.sh merge <run>/merged $base <tip of lane 1>
lanes.sh merge <run>/merged $base <tip of lane 2>
```

If `merge` reports conflicts, launch a coder in `<run>/merged` with a task file
that holds the `task.md` of the tasks involved and asks to resolve the
conflicts without giving up any decision, then `lanes.sh commit <run>/merged "merge"`. If the decisions
themselves conflict, ask the human.

Run the project's tests in `merged`: tasks that pass alone can break each
other. Then

```
lanes.sh apply <repo> $base <tip of merged>
```

puts the result into the human's working tree as uncommitted changes. It
refuses if a file it would change held uncommitted work or changed in the
meantime. Do not work around that: show the human the reason and the path of
`merged`.

Afterwards remove the worktrees with `lanes.sh remove <repo> <dir>`, but only
if `apply` succeeded. Finish with step 5 of `SKILL.md`, with one short summary
per task.
