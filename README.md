<div align="center">

# Reversed Spec-Driven Development

**We don't want to review code. We want to make decisions.**

[![npm](https://img.shields.io/npm/v/rsdd?style=flat-square&color=257de0)](https://www.npmjs.com/package/rsdd)
[![CI](https://img.shields.io/github/actions/workflow/status/iemqv/Reversed-spec-driven-development/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/iemqv/Reversed-spec-driven-development/actions/workflows/ci.yml)
[![license](https://img.shields.io/npm/l/rsdd?style=flat-square&color=666666)](LICENSE)

</div>

RSDD is a skill for coding agents like Claude Code. Before any code is written,
the agent walks through the implementation and gives you a list of the decisions
it would otherwise make on its own. You say which ones are wrong, and only then
it writes the code.

```sh
npx rsdd install
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/projects-dark.svg">
  <img alt="Requirements the task forgot to mention, and the agent still met: just coding 29.2%, SDD 74.5%, RSDD 84.4%" src="assets/projects-light.svg" width="800">
</picture>

<sub>Our own benchmark. We left requirements out of each task on purpose, let the
agent ask a simulated project owner, and checked the code with hidden tests.
[How we measured, and what to be careful about](#benchmark)</sub>

## Why

Coding agents make decisions for you and don't tell you. The task doesn't say how
long an import may take, so the agent writes `timeout=900` and moves on. Whether you
needed the data complete or needed it fast never comes up. You find out when it
breaks.

We had a project where we did everything you are supposed to do: interview, spec,
review, tests. The agent still made a lot of wrong decisions along the way, and we
found out when the project broke.

Our benchmark showed the same problem. Agents that were allowed to ask questions
missed 174 requirements in total, and 170 of those had never come up in the
conversation. When something did come up, the agent almost always got it right. So
the job is to get the decisions on the table.

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/flow-dark.svg">
  <img alt="Walk through the implementation, you decide, code" src="assets/flow-light.svg" width="800">
</picture>

In spec-driven development you write down what you want. Here it is reversed: the
agent writes down what it is about to decide for you, and you correct it.

Ask an agent whether it has questions, and it asks about what looks unclear in the
task. RSDD makes it read the code the task touches, picture the implementation and
go through it part by part: edge cases, failures, limits, existing data, who may do
what. Everything the task doesn't settle becomes a question or a line in the list,
even if the agent thinks the answer is obvious.

This is what you get. The task here is made up: "load the daily orders from the
supplier's API".

> **1. What matters more when the supplier is slow: finishing, or finishing on time?**
> **Default:** the import gives up after 15 minutes and keeps what it has loaded.
> **Risk:** on a slow day some orders are missing from the reports, and nothing
> says so.
>
> - **Default:** stop after 15 minutes, keep the partial data
> - **A:** no time limit, finish however long it takes
> - **B:** stop after 15 minutes, keep nothing and report an error
> - Not important, let the agent decide
>
> **This is what will be done where the task leaves it open. Which lines are wrong?**
>
> 2. A failed request is tried 3 more times, then the import stops.
> 3. An order that is already in the database is overwritten.
> 4. Orders the supplier has deleted stay in the database.

You pick A, answer "3: keep ours if it was edited by hand", and leave the rest alone.
A second agent with a clean context writes the code to your answers. At the end it
also names what it still had to decide itself.

You get at most 4 questions and 20 lines per task. Small tasks usually need far
fewer.

## Usage

| In your agent | What happens |
|---|---|
| `/rsdd <task>` | Asks you, then writes the code |
| `/rsdd <several tasks>` | Same for each task, in parallel where possible |
| `/rsdd review` | Finds the decisions in changes you already have, and fixes what you reject |
| `/rsdd review main..HEAD` | Same for a range of commits |

You can put several tasks into one prompt, in any order:

```
/rsdd Add CSV export to the reports page. Fix the redirect after login.
And put an export button into the toolbar.
```

The questions for all three come together at the start, and after that you are not
needed. The button needs the export, so those two are written one after the other.
The login fix has nothing to do with them and runs at the same time in its own git
worktree.

RSDD never commits to your branch. If you have uncommitted changes that aren't
part of the task, it stays away from those files.

## Install and update

You need Node.js 20.12 or newer. `npx rsdd install` looks for your agents and asks
where to put the skill. To skip the questions:

```sh
npx rsdd install --global --agent claude --yes
```

It knows where Claude Code, Codex, Cursor, Gemini CLI, OpenCode and pi keep their
skills. We have only tested RSDD itself with Claude Code, so if you try it
elsewhere, [tell us how it went](https://github.com/iemqv/Reversed-spec-driven-development/issues).

```sh
npx rsdd@latest update
npx rsdd uninstall
```

If you edited your copy of the skill, `update` asks before replacing it.

The skill checks npm for a new version at most once a day and tells you if there is
one. `RSDD_NO_UPDATE_CHECK=1` turns that off.

## Benchmark

The chart covers 8 tasks in two small Python projects, 3 runs each, with Claude Opus
5.5. Every task has requirements that its text doesn't mention. A model plays the
project owner: it knows them, but only answers what it is asked. "SDD" is an interview
with up to five questions, then a spec, then the code.

| | Hidden requirements met | Cost per task |
|---|---:|---:|
| Just coding | 29.2% | $0.61 |
| SDD | 74.5% | $1.81 |
| **RSDD** | **84.4%** | **$1.69** |

Some things to know before you trust the chart:

- The owner was a model, and it reads every line of the list. You might skim it.
- We wrote the tasks ourselves. Most of RSDD's lead over SDD comes from one of the two
  projects. In a smaller run on two other projects the two were about even: 76.7% for
  RSDD, 77.7% for SDD.
- SDD was limited to five questions per task; RSDD had four and the list. Without a
  limit SDD asked 19 questions per task on those other projects and reached 83.6%
  (one run).
- RSDD's instructions are much longer than the ones for SDD. We can't say how much
  comes from the list and how much from telling the agent where to look.
- None of the hidden requirements is about timeouts or retries like in the example
  above.
- In the benchmark the coder was not allowed to write comments and did not report what
  it still decided itself. In the skill it does both. Running several tasks in
  parallel wasn't part of the benchmark either.

The [experiment log](engine/DECISIONS.md) has every experiment, including the ones that didn't
go our way, and [`engine`](engine) has the code that ran them.

## License

[MIT](LICENSE)
