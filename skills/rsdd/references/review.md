# Decisions in code that already exists

The cycle is **reviewer** → **the human** → **fixer**. Reviewer and fixer are
separate subagents with a fresh context, as in `SKILL.md`. Do steps 0 and 1 of
`SKILL.md` first, with these additions.

## 1. Prepare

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
- **Diff.** Write `diff.patch`: `git diff` of the change, plus
  `git diff --no-index /dev/null <file>` for each new untracked file that
  belongs to it. Do not use `git add -N`: it changes the index.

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

## 3. The human decides

As in step 3 of `SKILL.md`, with two differences: the questions have **Now** and
**Keep** instead of Default, and the list is introduced with "This is what the
code does now where the task left it open. Which lines are wrong?"

Write `spec.md`: the content of `task.md`, then every question and every list
line with the human's answer, word for word where they wrote text. Mark each
one:

- **keep**: Keep, or a list line without an objection;
- **change**: A, B, free text, or a corrected list line;
- **agent's choice**: Not important.

## 4. Fix

If nothing is marked *change*, skip this step. Otherwise launch the fixer with
`agents/fixer.md` (`{{SPEC_FILE}}`, `{{DIFF_FILE}}`, `{{REPO_DIR}}`,
`{{PROTECTED_FILES}}`).

If it returns a **Question**, ask it as in step 3, append the answer to
`spec.md` and send it to the same fixer. After two such rounds, stop and hand
over to the human.

Finish with step 5 of `SKILL.md`, with the fixer's summary.
