<div align="center">

# Reversed Spec-Driven Development

**We don't want to review code. We want to make decisions.**

[![npm](https://img.shields.io/npm/v/rsdd?style=flat-square&color=257de0)](https://www.npmjs.com/package/rsdd)
[![CI](https://img.shields.io/github/actions/workflow/status/iemqv/Reversed-spec-driven-development/ci.yml?branch=main&style=flat-square&label=tests)](https://github.com/iemqv/Reversed-spec-driven-development/actions/workflows/ci.yml)
[![license](https://img.shields.io/npm/l/rsdd?style=flat-square&color=666666)](LICENSE)

</div>

RSDD is a skill for coding agents like Claude Code. The agent writes the code
first, then gives you a list of the decisions it made on its own. You say which
ones are wrong, and it fixes them.

```sh
npx rsdd install
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/projects-dark.svg">
  <img alt="Requirements the task forgot to mention, and the agent still met: just code it 29.2%, interview and spec first 74.5%, RSDD 84.1%" src="assets/projects-light.svg" width="800">
</picture>

<sub>Our own benchmark. We left requirements out of each task on purpose, let the
agent ask a simulated project owner, and checked the code with hidden tests.
[How we measured, and what to be careful about](#benchmark)</sub>

## Why

We had a project where we did everything you are supposed to do: interview, spec,
review, tests. The agent still made a lot of wrong decisions along the way and
never told us about them. We found out when the project broke.

Our benchmark showed the same problem. Agents that were allowed to ask questions
missed 174 requirements in total, and 170 of those had never come up in the
conversation. When something did come up, the agent almost always got it right.

You can catch these decisions by reading the whole diff, if you have the patience.
A longer spec helps too, but some questions only occur to you once the code is
there. With RSDD another agent reads the diff and writes the list for you.

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/flow-dark.svg">
  <img alt="Code, review, you decide, fix" src="assets/flow-light.svg" width="800">
</picture>

The reviewer is a separate agent with a clean context. It gets the task, the diff
and the repository, but none of the coder's explanations, so it can't be talked
into agreeing. It skips bugs and style and only collects choices that your task
left open.

Here is one from a benchmark run, shortened. The task asked for a function
`get_positive` that returns "only positive numbers", but both examples in the task
returned the negative ones. The coder went with the examples and wrote tests to
match, so everything was green. Then the reviewer asked:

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

The owner picked A and left the rest alone. A third agent changed the function and
its tests, and that was it.

You get at most 4 questions and 20 lines per task. Small tasks usually need far
fewer.

## Usage

| In your agent | What happens |
|---|---|
| `/rsdd <task>` | Writes the code, asks you, fixes it |
| `/rsdd <several tasks>` | Same for each task, in parallel where possible |
| `/rsdd review` | Skips the coding and looks at changes you already have |
| `/rsdd review main..HEAD` | Same for a range of commits |

You can put several tasks into one prompt, in any order:

```
/rsdd Add CSV export to the reports page. Fix the redirect after login.
And put an export button into the toolbar.
```

The button needs the export, so those two run one after the other. The login fix
has nothing to do with them and runs at the same time in its own git worktree. The
questions for all three come together at the end.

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

The chart covers 8 tasks in two small Python projects, 3 runs each. Every task has
requirements that its text doesn't mention. A model plays the project owner: it
knows them, but only answers what it is asked. "Interview and spec first" means up
to five questions, then a spec, then the code. A task cost $2.16 on average with
RSDD and $1.81 with the interview.

Some things to know before you trust the chart:

- The owner was a model, and it reads every line of the list. You might skim it.
- We wrote the tasks ourselves. Nearly all of RSDD's lead over the interview comes
  from one of the two projects. In the other they were about even.
- We can't say that asking *after* the code is what helps. It may be the list
  itself, whenever you get to see it.
- Running several tasks in parallel is new and wasn't part of this.

We also ran [HumanEvalComm](https://arxiv.org/abs/2406.00215), a public benchmark
of small functions with flawed descriptions. RSDD solved 99% of 120 tasks, compared
to 65% without questions. The interview got 99% as well, so that benchmark can't
tell the two apart.

[`DECISIONS.md`](DECISIONS.md) has every experiment, including the ones that didn't
go our way, and [`engine`](engine) has the code that ran them.

## Where the idea came from

[Review Beats Planning](https://arxiv.org/abs/2603.03406) (Miller, 2026) found that
writing code and then reviewing it beats planning first. In that paper models review
each other's code for bugs. We wanted to try the same order with a person in the
middle, making the decisions.

## License

[MIT](LICENSE)
