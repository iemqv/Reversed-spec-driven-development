---
name: rsdd
description: >
  Reversed Spec-Driven Development: write the code first, then show the human
  the decisions it made without telling them (at most 4 questions and a list
  of at most 20 decisions to object to), then fix the code against the
  answers. Takes one task or several in one prompt, and runs independent ones
  in parallel. Use for /rsdd, "rsdd", "code first, ask after". "/rsdd review"
  does the same for code that already exists: "what did you decide for me",
  "check the silent decisions".
---

# rsdd

You orchestrate the RSDD cycle: **coder** → **reviewer** → **the human** →
**fixer**. Coder, reviewer and fixer are separate subagents, each started with
a **fresh context** (in Claude Code: the Agent tool with a general-purpose
agent, **never** a fork, because a fork inherits this conversation). Each
receives only its brief from `agents/` next to this file, with the
placeholders filled in, and nothing else. You do not write, review or fix code
yourself.

If your environment has no subagents, start a new non-interactive session of
the same coding agent for each role. If that is impossible too, tell the human
before you start: a reviewer that remembers writing the code is not RSDD.

## Modes

| Call | What runs |
|---|---|
| `/rsdd <task>` | The full cycle, steps 1–6. |
| `/rsdd <several tasks>` | The full cycle for each task, in parallel where possible: read `references/several-tasks.md` now and follow it. |
| `/rsdd review [range or patch]` | Code that already exists: steps 1, 3, 4, 5 and 6. No coder. |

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

In **review** mode also:

- **Change.** Without an argument it is the uncommitted changes, or, if there
  are none, the commits of the current branch that its main branch does not
  have. Ask only if it is still unclear. The files of the change are not
  protected; other uncommitted work is.
- **Task.** `task.md` is the human's original request. If you do not know it,
  ask for it. If the human answered questions before the code was written,
  append a section `# Answers to questions about this task` with each question
  and the human's own answer, word for word.
- **Not the spec.** Do not give the reviewer a spec or plan that an agent
  wrote, and do not copy statements from it into `task.md`: it holds decisions
  the human may never have noticed. If there is nothing but a spec, tell the
  human so and use only what they say they decided themselves.

## 2. Code

Launch the coder with `agents/coder.md` (`{{TASK_FILE}}`, `{{REPO_DIR}}`,
`{{PROTECTED_FILES}}`). It replies `done` or `blocked: …`. If blocked, show
the reason to the human and stop.

## 3. Review

Write `diff.patch`: `git diff <base> -- <paths>` for the tracked files of the
change, plus `git diff --no-index /dev/null <file>` for each new untracked
file that belongs to it. Do not use `git add -N`: it changes the index.

If the coder added comments or docstrings, it broke its brief, and they may
carry its reasoning to the reviewer. Do not strip them yourself. Tell the
human and let them decide whether to go on.

Launch the reviewer with `agents/reviewer.md` (`{{TASK_FILE}}`,
`{{DIFF_FILE}}`, `{{REPO_DIR}}`). If `task.md` holds earlier answers, append
this to the prompt:

```
## Earlier answers

The task file also contains questions about this task that the human has already answered; these answers count as settled.
```

Pass nothing else: not the coder's reply, no opinion, no hints. If the output
has more than 4 questions or 20 list lines, or breaks the format, send it back
to the same reviewer once and name the violation. Save it as `review.md`.

## 4. The human decides

Speak the language of the conversation and keep the meaning.

1. **Questions**, in the reviewer's order. Use a tool for choosing options if
   there is one (in Claude Code, AskUserQuestion). Put Now and Risk into the
   question text so that it stands on its own. Options: **Keep**, **A**, **B**
   (if there is one), **Not important: let the agent decide**, and free text.
   Without such a tool, list them in chat with lettered options and accept
   short answers such as `1b, 2d, 3: <text>`.
2. **The list**, whole and numbered, in one message: "This is what the code
   does now where the task left it open. Which lines are wrong?" Leave no line
   out and do not say which ones you find right. The human answers with
   numbers and corrections, or "all fine".

Do not show "Core of the change". Do not answer for the human and do not argue
with the answers. If the reviewer found nothing, say so; do not invent
questions.

Write `spec.md`: the content of `task.md`, then every question and every list
line with the human's answer, word for word where they wrote text. Mark each
one:

- **keep**: Keep, or a list line without an objection;
- **change**: A, B, free text, or a corrected list line;
- **agent's choice**: Not important.

## 5. Fix

Launch the fixer with `agents/fixer.md` (`{{SPEC_FILE}}`, `{{DIFF_FILE}}`,
`{{REPO_DIR}}`, `{{PROTECTED_FILES}}`). After a coder, run it even if nothing
is marked *change*: it also writes the comments the coder was not allowed to
write. In review mode, skip it if nothing is marked *change*.

If it returns a **Question**, ask it as in step 4, append the answer to
`spec.md` and send it to the same fixer. After two such rounds, stop and hand
over to the human.

## 6. Finish

Check that no protected file changed and that no stray files appeared (caches,
virtual environments, temporary files). List any you find; do not delete them
yourself. Check the fixer's claims that matter against the code, and mark the
rest as unverified.

Show the human the fixer's summary with your corrections, `git diff --stat`
for the files of the run, and the run directory. **Do not commit** unless the
human asks.
