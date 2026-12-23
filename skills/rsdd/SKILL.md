---
name: rsdd
description: >
  Reversed Spec-Driven Development: before any code is written, walk through
  the implementation and show the human the decisions the task leaves open (at
  most 4 questions and a list of at most 20 decisions to object to), then
  write the code against the answers. Takes one task or several in one prompt,
  and runs independent ones in parallel. Use for /rsdd, "rsdd", "ask me
  before you decide". "/rsdd review" does the same for code that already
  exists: "what did you decide for me", "check the silent decisions".
---

# rsdd

You orchestrate the RSDD cycle: **asker** → **the human** → **coder**. Asker
and coder are separate subagents, each started with a **fresh context** (in
Claude Code: the Agent tool with a general-purpose agent, **never** a fork,
because a fork inherits this conversation). Each receives only its brief from
`agents/` next to this file, with the placeholders filled in, and nothing
else. You do not look for decisions or write code yourself.

If your environment has no subagents, start a new non-interactive session of
the same coding agent for each role. If that is impossible too, tell the human
before you start.

## Modes

| Call | What runs |
|---|---|
| `/rsdd <task>` | The full cycle, steps 1–5. |
| `/rsdd <several tasks>` | The full cycle for each task, in parallel where possible: read `references/several-tasks.md` now and follow it. |
| `/rsdd review [range or patch]` | Code that already exists: read `references/review.md` now and follow it. |

**One task or several?** Decide this yourself; the human does not have to say
it. Several means that the parts could be accepted or rejected separately: a
numbered list, "and also", unrelated areas. Steps towards one result are one
task. If in doubt, treat it as one.

## 0. Update notice

Run `node <directory of this file>/scripts/check-update.mjs`. If it prints a
line, show that line to the human once and go on; never update by yourself. If
it fails or prints nothing, say nothing.

## 1. Prepare

- **Run directory.** Create one outside the repository (`mktemp -d`) and tell
  the human its path. Nothing from the run goes into the repository.
- **Task.** Write `task.md`: the task as the human wrote it, word for word, not
  your summary.
- **Protected files.** Record `git status --porcelain` before anything runs.
  Every file already modified or untracked is someone else's work: list it in
  `protected.txt`. No agent may touch these files, and you must not stash,
  reset, revert or check out anything to work around them.
- **Base.** Record `git rev-parse HEAD`.

## 2. Find the decisions

Launch the asker with `agents/asker.md` (`{{TASK_FILE}}`, `{{REPO_DIR}}`).
Pass nothing else: no opinion, no hints. If the output has more than 4
questions or 20 list lines, or breaks the format, send it back to the same
asker once and name the violation. Save it as `decisions.md`. Check that the
asker changed nothing in the repository.

## 3. The human decides

Speak the language of the conversation and keep the meaning.

1. **Questions**, in the asker's order. Use a tool for choosing options if
   there is one (in Claude Code, AskUserQuestion). Put Default and Risk into
   the question text so that it stands on its own. Options: **Default**, **A**,
   **B** (if there is one), **Not important: let the agent decide**, and free
   text. Without such a tool, list them in chat with lettered options and
   accept short answers such as `1b, 2d, 3: <text>`.
2. **The list**, whole and numbered, in one message: "This is what will be done
   where the task leaves it open. Which lines are wrong?" Leave no line out and
   do not say which ones you find right. The human answers with numbers and
   corrections, or "all fine".

Do not show "Core of the change". Do not answer for the human and do not argue
with the answers. If the asker found nothing, say so and go on; do not invent
questions.

Append to `task.md`:

```
---

# Answers to questions about this task

The human who wrote the task answered these questions before the work started. The answers are part of the task.
```

Then every question with its options and the human's answer, and the whole list
with the human's corrections, word for word where they wrote text. End the
list with: `Every line that the answer does not correct stands as it is.`

## 4. Code

Launch the coder with `agents/coder.md` (`{{TASK_FILE}}`, `{{REPO_DIR}}`,
`{{PROTECTED_FILES}}`). If it replies `blocked: …`, show the reason to the
human and stop.

## 5. Finish

Check that no protected file changed and that no stray files appeared (caches,
virtual environments, temporary files). List any you find; do not delete them
yourself. Check that the code does what each answer says, and mark what you
could not check as unverified.

Show the human the coder's summary with your corrections, including what it
still decided itself, `git diff --stat` for the files of the run, and the run
directory. **Do not commit** unless the human asks.
