import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { isNewer } from "../skills/rsdd/scripts/check-update.mjs";

const repo = fileURLToPath(new URL("..", import.meta.url));
const version = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")).version;

function sandbox() {
  const home = mkdtempSync(join(tmpdir(), "rsdd-home-"));
  const cwd = join(home, "project");
  mkdirSync(cwd);
  mkdirSync(join(home, ".claude"));
  const node = (script, args, env = {}) =>
    new Promise((resolve) => {
      const child = spawn(process.execPath, [script, ...args], {
        cwd,
        env: {
          PATH: process.env.PATH, HOME: home, USERPROFILE: home, NO_COLOR: "1",
          RSDD_NO_UPDATE_CHECK: "1", ...env,
        },
      });
      let out = "";
      child.stdout.on("data", (data) => (out += data));
      child.stderr.on("data", (data) => (out += data));
      child.on("close", (code) => resolve({ code, out }));
    });
  return {
    home, cwd, node,
    run: (...args) => node(join(repo, "bin/rsdd.mjs"), args),
    skill: join(home, ".claude/skills/rsdd"),
  };
}

test("versions agree", () => {
  assert.equal(readFileSync(join(repo, "skills/rsdd/VERSION"), "utf8").trim(), version);
});

test("the skill's questions are the measured prompts with the limits filled in", () => {
  const read = (file) => readFileSync(join(repo, file), "utf8");
  for (const [brief, prompt] of [["asker", "list-before"], ["reviewer", "list-after"]]) {
    const measured = read(`eval/prompts/${prompt}.md`).split("\n---\n\n").slice(1).join("\n---\n\n")
      .replaceAll("{{QUESTION_LIMIT}}", "4").replaceAll("{{LINE_LIMIT}}", "20");
    assert.equal(read(`skills/rsdd/agents/${brief}.md`), measured);
  }
});

test("isNewer compares numbers and ignores what it cannot read", () => {
  assert.ok(isNewer("0.10.0", "0.9.9"));
  assert.ok(!isNewer("0.1.0", "0.1.0"));
  assert.ok(!isNewer("0.9.9", "0.10.0"));
  assert.ok(!isNewer("1.0.0-beta.1", "0.1.0"));
});

test("installs for the agents found, and into a project on request", async () => {
  const s = sandbox();
  assert.equal((await s.run("install", "--yes")).code, 0);
  for (const file of ["SKILL.md", "agents/asker.md", "agents/reviewer.md", "scripts/lanes.sh", "references/several-tasks.md", "references/review.md"]) {
    assert.ok(existsSync(join(s.skill, file)), file);
  }
  assert.ok(!existsSync(join(s.home, ".cursor")));
  await s.run("install", "--yes", "--project", "-a", "pi", "-a", "codex");
  assert.ok(existsSync(join(s.cwd, ".pi/skills/rsdd/SKILL.md")));
  assert.ok(existsSync(join(s.cwd, ".agents/skills/rsdd/SKILL.md")));
});

test("does not replace changed, foreign or linked copies without --force", async () => {
  const s = sandbox();
  await s.run("install", "--yes");
  const file = join(s.skill, "SKILL.md");
  writeFileSync(file, "mine");
  for (const command of ["install", "update", "uninstall"]) {
    assert.match((await s.run(command, "--yes")).out, /has local changes/);
    assert.equal(readFileSync(file, "utf8"), "mine");
  }
  await s.run("update", "--yes", "--force");
  assert.notEqual(readFileSync(file, "utf8"), "mine");

  const other = join(s.home, "checkout");
  mkdirSync(other);
  writeFileSync(join(other, "SKILL.md"), "source");
  mkdirSync(join(s.home, ".pi/agent/skills"), { recursive: true });
  symlinkSync(other, join(s.home, ".pi/agent/skills/rsdd"));
  assert.match((await s.run("install", "--yes", "-a", "pi")).out, /is a link/);
  await s.run("install", "--yes", "-a", "pi", "--force");
  assert.equal(readFileSync(join(other, "SKILL.md"), "utf8"), "source");
});

test("updates an old copy and uninstalls it", async () => {
  const s = sandbox();
  await s.run("install", "--yes");
  const marker = join(s.skill, ".rsdd-install.json");
  writeFileSync(marker, readFileSync(marker, "utf8").replace(`"version": "${version}"`, '"version": "0.0.1"'));
  assert.match((await s.run("update", "--yes")).out, /0\.0\.1 →/);
  assert.match((await s.run("update", "--yes")).out, /up to date/);
  await s.run("uninstall", "--yes");
  assert.ok(!existsSync(s.skill));
});

test("rejects unknown commands and agents", async () => {
  const s = sandbox();
  assert.equal((await s.run("explode")).code, 1);
  assert.equal((await s.run("install", "-a", "nobody")).code, 1);
});

test("the skill reports a newer version, asks once a day, and survives being offline", async () => {
  const s = sandbox();
  await s.run("install", "--yes");
  const script = join(s.skill, "scripts/check-update.mjs");
  let requests = 0;
  const server = createServer((_, reply) => {
    requests += 1;
    reply.end(JSON.stringify({ version: "99.0.0" }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const env = { RSDD_NO_UPDATE_CHECK: "", RSDD_REGISTRY: `http://127.0.0.1:${server.address().port}` };
  try {
    assert.match((await s.node(script, [], env)).out, /rsdd 99\.0\.0 is available/);
    assert.match((await s.node(script, [], env)).out, /99\.0\.0/);
    assert.equal(requests, 1);
    assert.equal((await s.node(script, [], { ...env, RSDD_NO_UPDATE_CHECK: "1" })).out, "");
  } finally {
    server.close();
  }
  const offline = sandbox();
  await offline.run("install", "--yes");
  const result = await offline.node(join(offline.skill, "scripts/check-update.mjs"), [], {
    RSDD_NO_UPDATE_CHECK: "", RSDD_REGISTRY: "http://127.0.0.1:1",
  });
  assert.deepEqual(result, { code: 0, out: "" });
});
