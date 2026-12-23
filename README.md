<div align="center">

# Reversed Spec-Driven Development

**We don't want to review code. We want to make decisions.**

[![npm](https://img.shields.io/npm/v/rsdd?style=flat-square&color=257de0)](https://www.npmjs.com/package/rsdd)
[![CI](https://img.shields.io/github/actions/workflow/status/iemqv/Reversed-spec-driven-development/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/iemqv/Reversed-spec-driven-development/actions/workflows/ci.yml)
[![license](https://img.shields.io/npm/l/rsdd?style=flat-square&color=666666)](LICENSE)

[Why](#why) · [How it works](#how-it-works) · [Usage](#usage) · [Results](#results) · [Limits](#limits)

</div>

RSDD is a skill for coding agents. The agent writes the code first. Then it
shows you, in plain words, what it decided for you, and changes whatever you
disagree with.

```sh
npx rsdd install
```

## Why

You ask an agent for a feature. It builds it, the tests pass, the summary sounds
right. Along the way it also decided what happens to existing records, who may
use the new button and what a failed payment looks like. It mentioned none of
that.

You have two ways to find out:

- **Read the whole diff.** The decisions are in there, spread over hundreds of
  lines that are fine.
- **Write a detailed spec first.** Then you have to think of every question
  before there is any code to raise it.

Silence is what does the damage. In our benchmark the agents that could ask
questions still missed 174 requirements. **170 of them had never come up in the
conversation.** What did come up was nearly always built correctly.

So RSDD brings the decisions up, and leaves the code to the agents.

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/flow-dark.svg">
  <img alt="Code, review, you decide, fix" src="assets/flow-light.svg" width="800">
</picture>

The reviewer starts with a clean context. It sees the task, the diff and the
repository, but not the reasoning of the agent that wrote the code. It does not
look for bugs. It looks for choices your task left open.

You get one message. This one is real, only shortened. The task was a function
`get_positive` that should "return only positive numbers", but both examples in
it returned the negative ones. The agent followed the examples, wrote tests that
agreed with it, and reported that it was done.

> **1. Keep the positive numbers or the negative ones?**
> **Now:** the code follows the examples and returns the numbers below zero. The
> new tests check this too, so they pass whichever reading is wrong.
> **Risk:** if "positive" was meant, every caller gets the opposite of what the
> name promises, with no error.
>
> - **Keep:** return negatives, matching the examples
> - **A:** return positives, matching the name and the description
> - **B:** return negatives and rename the function
> - Not important, let the agent decide
>
> **This is what the code does now. Which lines are wrong?**
>
> 2. Zero is never returned.
> 3. Results keep the order of the input, and repeated values stay.
> 4. Strings and `None` raise a `TypeError`; they are not skipped.

You answer `1a, the rest is fine`. A third agent makes that change, corrects the
tests and touches nothing else.

## Usage

| In your agent | What happens |
|---|---|
| `/rsdd <task>` | Code, your decisions, fix |
| `/rsdd <several tasks>` | The same for each task, in parallel where possible |
| `/rsdd review` | Your decisions on code that already exists |
| `/rsdd review main..HEAD` | The same for a range of commits |

**Several tasks.** Put them into one prompt and don't worry about the order:

```
/rsdd Add CSV export to the reports page. Fix the redirect after login.
And put an export button into the toolbar.
```

RSDD splits the prompt, sees that the button needs the export, and runs the
login fix next to them in its own git worktree. You are asked once, task by
task, when everything is ready.

**Your work is safe.** RSDD leaves uncommitted changes that are not part of the
task alone, and it does not commit to your branch.

## Results

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/projects-dark.svg">
  <img alt="Hidden requirements met: no questions 29.2%, interview, spec, code 74.5%, RSDD 84.1%" src="assets/projects-light.svg" width="800">
</picture>

Each task has requirements that its text does not mention, and a simulated owner
who knows them and answers only what is asked. Hidden tests then check the code.
"Interview, spec, code" may ask five questions before it starts.

All sessions used Claude Opus 5.5. A task cost $2.16 on average with RSDD and
$1.81 with the interview.

On [HumanEvalComm](https://arxiv.org/abs/2406.00215), a public benchmark of small
functions with flawed descriptions, RSDD solved 99% of 120 tasks, up from 65%
without questions. The interview did equally well: these tasks are too small to
tell the two apart.

## Limits

- **The owner was a model.** It reads every line. You may skim the list, and
  what you skim over stays in the code.
- **Our tasks are synthetic,** in small Python projects. Nearly all of the lead
  over the interview came from one of the two projects.
- **We have not shown that asking after the code is what helps.** Showing the
  list of decisions may matter more than when you see it.
- **Parallel tasks are new** and were not part of the benchmark.

Every experiment, including those that went against us, is in
[`DECISIONS.md`](DECISIONS.md). The engine that ran them is in
[`engine`](engine).

## Install and update

`npx rsdd install` finds your agents and asks where to put the skill. It needs
Node.js 20.12 or newer.

```sh
npx rsdd install --global --agent claude --yes   # no questions
npx rsdd@latest update                           # update every copy
npx rsdd uninstall
```

It can install for Claude Code, Codex, Cursor, Gemini CLI, OpenCode and pi. We
have tested the method only with Claude Code. Copies you have edited are not
replaced without asking.

The skill tells you when a new version is out. For that it asks the npm registry
for the latest version, at most once a day. Set `RSDD_NO_UPDATE_CHECK=1` to turn
this off.

## Background

The project began with
[Review Beats Planning](https://arxiv.org/abs/2603.03406) (Miller, 2026), where
code, review and fix beat planning first. That paper has models look for bugs,
with no human involved. RSDD asks a different question: what did the agent decide
that was yours to decide?

## License

[MIT](LICENSE)
