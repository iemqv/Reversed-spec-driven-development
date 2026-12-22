# Reversed Spec-Driven Development (RSDD)

Ask the human **after** the code is written, not before.

## The problem

A coding agent makes decisions that were not in the task and does not say so:
what happens to existing data, who may do what, how failures behave, which
dependency to add. Interviewing the human before coding ("grill me") helps
little: before the code exists, the agent does not yet know which decisions it
will face, so it asks about secondary things.

## The idea

1. **Agent A** writes the code right away, asking nothing.
2. **Agent B**, in a clean context, reads only the task, the diff and the
   repository, and finds the important decisions the task did not settle.
3. **The human** answers questions about those decisions. The answers become
   the spec.
4. **Agent C** fixes the code against the spec.

This is not generating documentation for existing code, and it is not ordinary
bug hunting. The subject of the review is **decisions made on the human's
behalf**.

## Research background

RSDD grew out of a paper by Jan Miller,
["Review Beats Planning: Dual-Model Interaction Patterns for Code Synthesis"](https://arxiv.org/abs/2603.03406)
(arXiv:2603.03406, 2026). The paper compares interaction patterns between two
models. On HumanEval+, a *code → review → fix* pipeline reached 87.8%, versus
75.6% for *plan → code* and 78.0% for a single coder. On MBPP+, whose task
statements are sparser, the gain from review was only +2.3 pp, versus +9.8 pp
on HumanEval+.

**These are the paper's results, not RSDD's.** The paper involves no human in
the loop. Putting the human between review and fix, and asking them about
decisions rather than letting a model fix bugs, is this project's own
hypothesis. **It has not been tested yet.**

## Status

Early: step 3 of the plan below (the evaluation) is in progress, with one of five tasks run by hand. What exists today:

- [`skills/rsdd`](skills/rsdd): the whole cycle as a skill for a coding agent
  (written for Claude Code). The orchestrator in `SKILL.md` launches agents A,
  B and C as separate clean-context subagents with the briefs in
  [`agents/`](skills/rsdd/agents), and asks the human in between.

- [`engine`](engine): `rsdd-eval`, the evaluation engine (Rust). It runs the
  three variants of [the evaluation](docs/evaluation.md) in separate git
  worktrees through Claude Code or pi, blinds and shuffles their questions,
  records the human's marks and writes the task report and the summary. See
  [`docs/engine-design.md`](docs/engine-design.md) and
  [`DECISIONS.md`](DECISIONS.md). Build and test with `cargo test` in
  `engine/`. It has not yet run a real task end to end.

## Rules

- Agent B sees no reasoning or report from agent A: only the task, the diff
  and the repository.
- Agent A writes no comments or docstrings, since they would carry its
  reasoning into the diff. Agent C writes them after the review.
- At most 5 questions, most important first. If nothing is important, no
  questions are invented.
- A decision is **important** if a mistake in it would noticeably affect
  users, data, security or architecture, **and** would be expensive to fix or
  easy to miss.
- Each question is about one decision. It states what the code does now and
  where, and what that risks, and it is understandable without reading the
  code.
- The human answers by picking an option, interactively if the agent's
  environment allows it: keep the current behaviour, one of one or two
  concrete alternatives, "not important, let the agent decide", or their own
  text. The answers become the spec.
- Agent C changes only what the spec requires. A new important decision goes
  back to the human as a question.
- Other people's uncommitted changes are never touched. Nothing is committed
  unless the human asks.

## Install

Copy or symlink the skill into your skills directory:

```sh
# for one project
mkdir -p .claude/skills && ln -s /path/to/rsdd/skills/rsdd .claude/skills/rsdd
# or for all projects
ln -s /path/to/rsdd/skills/rsdd ~/.claude/skills/rsdd
```

## Usage

- `/rsdd <task>` runs the full cycle: A codes, B asks you at most 5
  questions, C fixes the code against your answers. Nothing is committed.
- `/rsdd review` reviews a change that already exists (uncommitted changes, a
  git range or a patch file) and asks you the questions.

Run artifacts (task, diff, review, spec) go to a temporary directory outside
the repository.

## Plan

1. Build agent B and check it on one existing diff. Stop and show the found
   decisions to a human. *(done)*
2. After approval, assemble the full A → B → human → C cycle and run it on a
   small task. *(current)*
3. Compare with grill-me on 5 real tasks. A human decides which questions are
   important.

The hypothesis holds if, on average, at least 3 of 5 questions are important,
and on at least 3 of the 5 tasks RSDD finds an important decision that
grill-me missed.

A CLI, a Rust implementation, multiple runs and settings are out of scope
until then. So is a question limit that scales with the size of the task
(a fixed 5 fits small tasks, but a large one may warrant far more).

## License

[MIT](LICENSE)
