---
name: decision-check
description: >
  Show the human the decisions a finished change made without telling them: at
  most 4 questions and a list of at most 20 decisions to object to, then fix
  the code against the answers. Use after any way of working (SDD, a plan, a
  plain request). Use for /decision-check, "what did you decide for me",
  "check the silent decisions".
---

# decision-check

A change is finished. You find the decisions in it that the human never made,
let the human object, and have the code corrected. The reviewer and the fixer
are separate subagents with a **fresh context** (in Claude Code: the Agent
tool with a general-purpose agent, **never** a fork). Each receives only its
brief from `agents/` next to this file, with the placeholders filled in. You
do not review or fix code yourself.

## 1. Prepare

- Create a directory outside the repository with `mktemp -d`. Nothing from the
  check goes into the repository.
- **Change.** Ask only if it is unclear which change is meant: uncommitted
  changes, or a git range. Write `diff.patch` with `git diff`, plus
  `git diff --no-index /dev/null <file>` for new untracked files that belong to
  the change. Do not use `git add -N`.
- **Protected files.** Modified or untracked files that do not belong to the
  change are someone else's work. List them in `protected.txt`. Nobody may
  touch them.
- **Task.** Write `task.md`: the human's original request, word for word. If
  the human answered questions before the code was written, append a section
  `# Answers to questions about this task` with each question and the human's
  own answer, word for word.
- **Not the spec.** Do not give the reviewer a spec or plan that an agent
  wrote, and do not copy statements from it into `task.md`. Such a text holds
  decisions the human may never have noticed. If there is nothing but a spec,
  tell the human so, and use only what they say they decided themselves.

## 2. Review

Launch the reviewer with `agents/reviewer.md` (`{{TASK_FILE}}`,
`{{DIFF_FILE}}`, `{{REPO_DIR}}`). If `task.md` holds earlier answers, append
this to the prompt:

```
## Earlier answers

The task file also contains questions about this task that the human has already answered; these answers count as settled.
```

Pass nothing else: no report of the coder, no opinion, no hints. If the output
has more than 4 questions or 20 list lines, or breaks the format, send it back
to the same reviewer once and name the violation. Save it as `review.md`.

## 3. The human

Speak the language of the conversation and keep the meaning.

1. Ask the questions, each with **Now** and **Risk**, and the options Keep, A,
   B (if there is one), "not important", or free text. Use a tool for choosing
   options if there is one.
2. Show the whole list, numbered, in one message: "This is what the code does
   now. Which lines are wrong?" Leave no line out and do not say which ones you
   find right. The human answers with numbers and corrections, or "all fine".

Do not show "Core of the change". Do not answer for the human.

## 4. Fix

Write `spec.md`: the content of `task.md`, then every decision with the human's
answer, marked *keep*, *change* or *agent's choice*. List lines without an
objection are *keep*. If nothing is marked *change*, skip this step.
Otherwise launch the fixer with `agents/fixer.md` (`{{SPEC_FILE}}`,
`{{DIFF_FILE}}`, `{{REPO_DIR}}`, `{{PROTECTED_FILES}}`). If it returns a
question, ask the human and send the answer to the same fixer, at most twice.

Then check that no protected file changed and check the fixer's claims against
the code. Show its summary and `git diff --stat`. **Do not commit** unless the
human asks.

## 5. Field log

Only if the directory `~/rsdd-field` exists. It is private: never copy
anything from it into a repository or send it anywhere.

For every corrected decision ask the human in one message, once:
**how bad would it have been**: 1 small, 2 noticeable, 3 would have broken
something important. Do not press for an answer.

Append one line of JSON to `~/rsdd-field/log.jsonl`:

- `date`, `project` (a short alias the human chooses), `model`;
- `before`: `sdd`, `plan`, `questions` or `none`;
- `diff_lines`, `questions`, `list_lines`;
- `corrected`: a list of `{"from": "question" or "list", "position", "severity",
  "about": <general wording without names or data from the project>}`;
- `not_important`: number of questions answered so.

`/decision-check missed <text>`: the human found a wrong decision later that
the check did not show. Append `{"date", "project", "missed": <general
wording>, "severity"}`. Do nothing else.
