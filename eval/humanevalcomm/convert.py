#!/usr/bin/env python3
"""Turn HumanEvalComm (arXiv:2406.00215) into a project for `rsdd-eval bench`.

    git clone https://github.com/jie-jw-wu/human-eval-comm
    python3 convert.py human-eval-comm/Benchmark/HumanEvalComm_v2.jsonl OUT --sample 20

Each modified description becomes a task and the original description is the
intent that only the simulated owner sees. R1 passes if all test cases of the
problem pass, so the share of requirements passed is pass@1. As in the
benchmark's own evaluation, a result counts if it prints as expected, a case
may take 3 seconds, and the function may be called `candidate`. Unlike there,
the 100 cases of problem 32 that call a second function are run, not failed.

The benchmark states no license, so its data must stay out of this repository.
"""

import argparse
import json
import random
import re
import subprocess
import sys
import tempfile
from pathlib import Path

KINDS = ["1a", "1c", "1p", "2ac", "2cp", "2ap"]

README = """# solution

One Python 3 module, `solution.py`, that uses only the standard library.
Every task describes one function to write in it.
"""

TASK = """Implement this function in `solution.py`:

```python
{prompt}
```
"""

PROJECT = """# Project

A single Python module with one function, used by other code. The function must
behave as described in the intent. Anything the intent does not mention is up to
the developer.
"""

INTENT = """# Intent

### R1. The function behaves as in the original description

This is the original description. Where the task says something else, or says
less, this description is what you want. The name of the function does not
matter: the developer keeps the name from the task.

```python
{prompt}
```
"""

SUPPORT = '''import importlib.util
import math
import os
import signal

NAMES = {names!r}
_spec = importlib.util.spec_from_file_location("solution", os.path.join(os.getcwd(), "solution.py"))
solution = importlib.util.module_from_spec(_spec)


def _expired(*_):
    raise TimeoutError("more than 3 seconds")


class limit:
    def __enter__(self):
        signal.signal(signal.SIGALRM, _expired)
        signal.alarm(3)

    def __exit__(self, *_):
        signal.alarm(0)


with limit():
    _spec.loader.exec_module(solution)
function = next(getattr(solution, n) for n in NAMES if hasattr(solution, n))


def poly(xs, x):
    return sum(c * math.pow(x, i) for i, c in enumerate(xs))
'''


def names(problem, prompt):
    found = re.findall(r"^def (\w+)", prompt, re.M)
    return list(dict.fromkeys([problem["entry_point"], "candidate", *found[-1:]]))


def tests(problem, prompt):
    # Every case is a function of its own, so that the failed ones are listed.
    text = "import unittest\n\nfrom support import function, limit, math, poly\n\n\n"
    text += "class Cases(unittest.TestCase):\n    maxDiff = None\n\n"
    text += "    def test_basic_function_exists(self):\n        self.assertTrue(callable(function))\n"
    for i, case in enumerate(problem["test_case"]):
        text += f"\n    def test_r1_case_{i:03}(self):\n        with limit():\n"
        relation = case["relation"]
        if relation == "==":
            text += f"            got = str(function({case['input']}))\n"
            text += f"        self.assertEqual(got.strip(), {case['output'].strip()!r})\n"
        elif "$demo$" in relation:
            text += f"            got = function({case['input']})\n"
            text += f"        self.assertLess(math.fabs(poly({case['input']}, got)), 1e-4)\n"
        else:
            text += f"            self.assertTrue({relation.replace('candidate', 'function')})\n"
    return text, SUPPORT.format(names=names(problem, prompt))


def choose(problems, sample, seed):
    """All variants, or `sample` of them: the kinds in turn, no problem twice."""
    pool = {k: [p for p in problems if p.get(f"prompt{k}")] for k in KINDS}
    if not sample:
        return [(p, k) for k in KINDS for p in pool[k]]
    rng = random.Random(seed)
    for items in pool.values():
        rng.shuffle(items)
    chosen, used = [], set()
    while len(chosen) < sample:
        before = len(chosen)
        for kind in KINDS:
            item = next((p for p in pool[kind] if p["name"] not in used), None)
            if item and len(chosen) < sample:
                used.add(item["name"])
                chosen.append((item, kind))
        if len(chosen) == before:
            sys.exit(f"only {before} different problems are available")
    return chosen


def git(repo, *args):
    ident = ["-c", "user.name=bench", "-c", "user.email=bench@localhost", "-c", "commit.gpgsign=false"]
    subprocess.run(["git", "-C", repo, *ident, *args], check=True)


def reference_fails(problem, hidden):
    with tempfile.TemporaryDirectory() as work:
        Path(work, "solution.py").write_text(problem["solution"])
        run = subprocess.run(
            [sys.executable, "-B", "-m", "unittest", "discover", "-s", hidden.resolve()],
            cwd=work, capture_output=True, text=True,
        )
        return run.returncode and run.stderr[-1500:]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("dataset", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--sample", type=int, default=0, help="0 takes everything")
    parser.add_argument("--seed", type=int, default=0)
    args = parser.parse_args()
    if args.out.exists():
        sys.exit(f"{args.out} already exists")
    problems = [json.loads(line) for line in args.dataset.read_text().splitlines()]

    repo = args.out / "repo"
    repo.mkdir(parents=True)
    (repo / "README.md").write_text(README)
    (repo / ".gitignore").write_text("__pycache__/\n")
    git(repo, "init", "-q")
    git(repo, "add", "-A")
    git(repo, "commit", "-qm", "Start")
    (args.out / "intent").mkdir()
    (args.out / "intent/project.md").write_text(PROJECT)

    broken = 0
    for problem, kind in choose(problems, args.sample, args.seed):
        task_id = f"h{int(problem['name'].split('/')[1]):03}-{kind}"
        prompt = problem[f"prompt{kind}"].strip()
        task = args.out / "tasks" / task_id
        hidden = task / "hidden_tests"
        hidden.mkdir(parents=True)
        (task / "task.md").write_text(TASK.format(prompt=prompt))
        (task / "intent.md").write_text(INTENT.format(prompt=problem["prompt"].strip()))
        (task / "expected.json").write_text(json.dumps({"R1": {"class": "task", "weight": 1, "naive_passes": False}}))
        cases, support = tests(problem, prompt)
        (hidden / "test_cases.py").write_text(cases)
        (hidden / "support.py").write_text(support)
        if error := reference_fails(problem, hidden):
            broken += 1
            print(f"{task_id}: the reference solution fails\n{error}", file=sys.stderr)
        else:
            print(task_id)
    sys.exit(bool(broken))


if __name__ == "__main__":
    main()
