import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("../skills/rsdd/scripts/lanes.sh", import.meta.url));
const lanes = (...args) => execFileSync("bash", [script, ...args], { encoding: "utf8", stdio: "pipe" }).trim();
const fails = (...args) => {
  const result = spawnSync("bash", [script, ...args], { encoding: "utf8" });
  assert.notEqual(result.status, 0);
  return result.stderr;
};

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "rsdd-lanes-"));
  const repo = join(root, "my repo");
  const git = (...args) => execFileSync("git", ["-C", repo, ...args], { encoding: "utf8", stdio: "pipe" });
  execFileSync("git", ["init", "-q", repo]);
  const put = (dir, file, text) => writeFileSync(join(dir, file), text);
  const get = (file) => readFileSync(join(repo, file), "utf8");
  const lines = Array.from({ length: 20 }, (_, i) => `line ${i}\n`).join("");
  put(repo, "shared.txt", lines);
  put(repo, "mine.txt", "old\n");
  put(repo, ".gitignore", "secret\n");
  git("add", "-A");
  git("-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "base");
  // The human's own unfinished work: staged, unstaged and untracked.
  put(repo, "mine.txt", "staged\n");
  git("add", "mine.txt");
  put(repo, "mine.txt", "unstaged\n");
  put(repo, "draft.txt", "draft\n");
  put(repo, "secret", "s\n");
  return { root, repo, git, put, get, lines };
}

test("parallel lanes end as uncommitted changes and leave the human's work alone", () => {
  const f = fixture();
  const state = () => [f.git("status", "--porcelain"), f.git("diff", "--cached"), f.git("rev-parse", "HEAD"), f.git("stash", "list")];
  const before = state();
  const base = lanes("snapshot", f.repo);
  const [one, two, merged] = ["one", "two", "merged"].map((name) => join(f.root, name));
  for (const dir of [one, two, merged]) lanes("add", f.repo, dir, base);
  assert.equal(readFileSync(join(one, "draft.txt"), "utf8"), "draft\n");
  assert.ok(!existsSync(join(one, "secret")));

  f.put(one, "shared.txt", f.lines.replace("line 1\n", "ONE\n"));
  f.put(one, "new.bin", Buffer.from([0, 1, 2, 255]));
  f.put(two, "shared.txt", f.lines.replace("line 18\n", "TWO\n"));
  const tips = [lanes("commit", one, "task 1"), lanes("commit", two, "task 2")];
  assert.deepEqual(state(), before);

  lanes("merge", merged, base, tips[0]);
  const result = lanes("merge", merged, base, tips[1]);
  assert.deepEqual(lanes("apply", f.repo, base, result).split("\n"), ["new.bin", "shared.txt"]);
  assert.match(f.get("shared.txt"), /ONE[^]*TWO/);
  assert.deepEqual([f.get("mine.txt"), f.get("draft.txt")], ["unstaged\n", "draft\n"]);
  assert.deepEqual([f.git("diff", "--cached"), f.git("rev-parse", "HEAD")], [before[1], before[2]]);

  for (const dir of [one, two, merged]) lanes("remove", f.repo, dir);
  assert.equal(f.git("worktree", "list").trim().split("\n").length, 1);
});

test("a conflict is reported and must be resolved before going on", () => {
  const f = fixture();
  const base = lanes("snapshot", f.repo);
  const [one, two, merged] = ["one", "two", "merged"].map((name) => join(f.root, name));
  for (const dir of [one, two, merged]) lanes("add", f.repo, dir, base);
  f.put(one, "shared.txt", f.lines.replace("line 5\n", "ONE\n"));
  f.put(two, "shared.txt", f.lines.replace("line 5\n", "TWO\n"));
  lanes("merge", merged, base, lanes("commit", one, "1"));
  assert.match(fails("merge", merged, base, lanes("commit", two, "2")), /conflicts in:\nshared\.txt/);
  assert.match(fails("commit", merged, "merge"), /conflict markers/);
  f.put(merged, "shared.txt", f.lines.replace("line 5\n", "BOTH\n"));
  lanes("apply", f.repo, base, lanes("commit", merged, "merge"));
  assert.match(f.get("shared.txt"), /BOTH/);
});

test("apply refuses files with other work and writes nothing", () => {
  const f = fixture();
  const base = lanes("snapshot", f.repo);
  const lane = join(f.root, "lane");
  lanes("add", f.repo, lane, base);
  f.put(lane, "mine.txt", "agent\n");
  f.put(lane, "other.txt", "agent\n");
  const tip = lanes("commit", lane, "1");
  assert.match(fails("apply", f.repo, base, tip), /mine\.txt/);
  assert.equal(f.get("mine.txt"), "unstaged\n");
  assert.ok(!existsSync(join(f.repo, "other.txt")));

  // Changed by the human while the agents were working.
  f.put(lane, "mine.txt", "unstaged\n");
  f.put(lane, "shared.txt", "agent\n");
  const next = lanes("commit", lane, "2");
  f.put(f.repo, "shared.txt", "human\n");
  assert.match(fails("apply", f.repo, base, next), /shared\.txt/);
  assert.equal(f.get("shared.txt"), "human\n");
});
