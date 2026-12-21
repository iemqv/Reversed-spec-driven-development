---
name: rsdd
description: >
  Reversed Spec-Driven Development: write code first, then find the important
  decisions it made that the task did not settle, ask the human about them
  (at most 5 questions), and fix the code against the answers. Use for /rsdd,
  "rsdd", "code first, ask after". "/rsdd review" runs only the review stage
  on an existing change: "what did you decide for me".
---

# rsdd

You orchestrate the RSDD cycle: **A** codes → **B** reviews → **the human**
answers → **C** fixes. A, B and C are separate subagents, each started with a
**fresh context** (in Claude Code: the Agent tool with a general-purpose agent,
**never** a fork, because a fork inherits this conversation). Each receives
only its brief from `agents/` next to this file, with the placeholders
substituted, and nothing else. You do not write, review or fix code yourself.

Modes:

- `/rsdd <task>`: the full cycle, steps 1–7.
- `/rsdd review`: the review and the questions only, on an existing change.
  Run steps 1, 3, 4 and 5, then stop. For step 1, ask for the task text the
  coding agent was given and for the change (uncommitted changes, a git range
  or a patch file). The change's files are not protected, but any other
  uncommitted work is.

## 1. Prepare

- **Task.** Take the task text verbatim, as the human wrote it. Not your
  summary.
- **Run directory.** Create a directory outside the repository (`mktemp -d`)
  and write `task.md` there. Nothing from the run goes into the repository.
  Tell the human its path.
- **Protected files.** Record `git status --porcelain` before anything runs.
  Every file already modified or untracked is someone else's work: list it in
  `protected.txt`. No agent may touch these files, and you must not stash,
  reset, revert or checkout anything to work around them.
- **Base.** Record `git rev-parse HEAD`.

## 2. Agent A: code

Launch A with `agents/coder.md` (`{{TASK_FILE}}`, `{{REPO_DIR}}`,
`{{PROTECTED_FILES}}`). A replies `done` or `blocked: …`. If blocked, show the
reason to the human and stop.

## 3. Collect the diff

Write `diff.patch`: `git diff <base> -- <paths>` for the tracked files that
changed and are not protected, plus `git diff --no-index /dev/null <file>` for
each new untracked file not in the protected list. Do not use `git add -N`:
it changes the index.

If the diff adds comments or docstrings, A broke its brief, and they may carry
its reasoning to the reviewer. Do not strip them yourself. Tell the human and
let them decide whether to go on.

## 4. Agent B: review

Launch B with `agents/reviewer.md` (`{{TASK_FILE}}`, `{{DIFF_FILE}}`,
`{{REPO_DIR}}`). Pass nothing from A: not its reply, not your opinion of the
change, no hints.

Check B's output. If it breaks a rule, send it back to the same B once,
naming the violation:

- at most 5 questions, ordered by importance;
- each question is about one decision and has **Now** (with location),
  **Risk**, **Question** and **Options** (Keep, A, optional B);
- each question can be understood without reading the code;
- nothing invented: "no important decisions" is a valid result;
- no style or plain bug items in the main list.

Save the result as `review.md`.

## 5. The human: answer

Ask the questions in B's order, in the language of the conversation, keeping
their meaning.

**Ask interactively when you can.** If your environment has a tool that lets
the human pick from options (in Claude Code, AskUserQuestion; other agents
have their own), use it. Put Now and Risk in the question text so it stands
on its own, and give these options:

1. **Keep:** B's label for the current behaviour;
2. **A:** B's first alternative;
3. **B:** B's second alternative, if there is one;
4. **Not important: let the agent decide** (the code stays as it is);
5. **Other**: free text. Add it yourself if the tool does not.

If the tool limits the number of questions per call, ask in batches, most
important first. If there is no such tool, list the questions in chat, each
with lettered options (a = Keep, b, c, d = not important, or the human's own
text), and accept short answers such as `1b, 2d, 3: <text>`.

Do not answer any question yourself and do not argue with the answers.

Write `spec.md`:

```
# Spec
## Task
<task, verbatim>
## Decisions
1. <decision title>: <chosen option's label and line; or the human's own text, verbatim>
   [keep | change | agent's choice]
...
```

Mark an answer **keep** for Keep, **change** for A, B or Other, and **agent's
choice** for Not important. Show the spec to the human.

## 6. Agent C: fix

Launch C with `agents/fixer.md` (`{{SPEC_FILE}}`, `{{DIFF_FILE}}`,
`{{REPO_DIR}}`, `{{PROTECTED_FILES}}`). Run C even if every decision is keep:
C also adds the comments and docstrings that A was not allowed to write.

If C returns a **Question**, ask it as in step 5. Append the answer to
`spec.md` and send it to the same C to continue. After two such rounds, stop
and hand over to the human.

## 7. Finish

Check, comparing with step 1:

- no protected file changed;
- no new untracked files appeared besides those that belong to the change
  (caches, virtual environments, temporary files). List any you find to the
  human; do not delete anything yourself.

Do not relay C's claims as facts. Check the claims that matter against the
code, and mark the rest as unverified.

Then show the human:

- C's summary, with corrections from your checks;
- `git diff --stat` for the files the run changed;
- the run directory.

**Do not commit** unless the human asks.
