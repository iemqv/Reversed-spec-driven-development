#!/usr/bin/env node
import { createHash } from "node:crypto";
import {
  cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, styleText } from "node:util";
import * as p from "@clack/prompts";
import { isNewer, latestVersion } from "../skills/rsdd/scripts/check-update.mjs";

const SOURCE = join(dirname(fileURLToPath(import.meta.url)), "..", "skills", "rsdd");
const VERSION = readFileSync(join(SOURCE, "VERSION"), "utf8").trim();
const MARKER = ".rsdd-install.json";

// Where each agent looks for skills. `home` tells whether it is in use here.
const AGENTS = {
  claude: { name: "Claude Code", home: ".claude", user: ".claude/skills", project: ".claude/skills" },
  codex: { name: "Codex", home: ".codex", user: ".agents/skills", project: ".agents/skills" },
  cursor: { name: "Cursor", home: ".cursor", user: ".cursor/skills", project: ".cursor/skills" },
  gemini: { name: "Gemini CLI", home: ".gemini", user: ".gemini/skills", project: ".gemini/skills" },
  opencode: { name: "OpenCode", home: ".config/opencode", user: ".config/opencode/skills", project: ".opencode/skills" },
  pi: { name: "pi", home: ".pi", user: ".pi/agent/skills", project: ".pi/skills" },
};

const HELP = `rsdd ${VERSION}: Reversed Spec-Driven Development

  npx rsdd install      choose agents and install the skill
  npx rsdd update       update every copy in your home and this project
  npx rsdd uninstall    remove them

Options
  -a, --agent <name>    ${Object.keys(AGENTS).join(", ")}; repeatable
  -g, --global          for all your projects
  -p, --project         only for the current directory
  -y, --yes             no questions
  -f, --force           replace a copy that you changed
  -h, --help
  -v, --version`;

const dim = (text) => styleText("dim", text);
const bold = (text) => styleText("bold", text);

class Stop extends Error {}

const root = (scope) => (scope === "user" ? homedir() : process.cwd());
const target = (agent, scope) => join(root(scope), ...AGENTS[agent][scope].split("/"), "rsdd");
const shown = (path) => {
  const short = relative(homedir(), path);
  return short.startsWith("..") ? path : `~${sep}${short}`;
};

function files(dir, base = dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return files(path, base);
    return entry.name === MARKER ? [] : [relative(base, path).split(sep).join("/")];
  });
}

function hashes(dir) {
  const hash = (file) => createHash("sha256").update(readFileSync(join(dir, file))).digest("hex");
  return Object.fromEntries(files(dir).sort().map((file) => [file, hash(file)]));
}

/** none, link, foreign (not from this installer), changed or clean. */
function inspect(dir) {
  const stat = lstatSync(dir, { throwIfNoEntry: false });
  if (!stat) return { state: "none" };
  if (stat.isSymbolicLink()) return { state: "link" };
  if (!existsSync(join(dir, MARKER))) return { state: "foreign" };
  try {
    const marker = JSON.parse(readFileSync(join(dir, MARKER), "utf8"));
    const same = JSON.stringify(marker.files) === JSON.stringify(hashes(dir));
    return { state: same ? "clean" : "changed", version: marker.version };
  } catch {
    return { state: "changed" };
  }
}

const REASON = {
  link: "is a link",
  foreign: "was not installed by this command",
  changed: "has local changes",
};

function write(dir) {
  const fresh = `${dir}.new-${process.pid}`;
  mkdirSync(dirname(dir), { recursive: true });
  try {
    cpSync(SOURCE, fresh, { recursive: true });
    writeFileSync(join(fresh, MARKER), `${JSON.stringify({ version: VERSION, files: hashes(fresh) }, null, 2)}\n`);
    rmSync(dir, { recursive: true, force: true });
    renameSync(fresh, dir);
  } finally {
    rmSync(fresh, { recursive: true, force: true });
  }
}

async function ask(prompt) {
  const answer = await prompt;
  if (p.isCancel(answer)) throw new Stop("Nothing was changed.");
  return answer;
}

/** Whether a copy that is not clean may be replaced or removed. */
async function allowed(dir, state, options, verb) {
  if (state === "none" || state === "clean" || options.force) return true;
  const text = `${shown(dir)} ${REASON[state]}`;
  if (options.interactive) {
    return ask(p.confirm({ message: `${text}. ${verb} it?`, initialValue: false }));
  }
  p.log.warn(`${text}; skipped. Use --force to ${verb.toLowerCase()} it.`);
  return false;
}

async function install(options) {
  let agents = options.agents;
  if (!agents.length) {
    const found = Object.keys(AGENTS).filter((id) => existsSync(join(homedir(), AGENTS[id].home)));
    if (options.interactive) {
      agents = await ask(p.multiselect({
        message: "Which agents should get the skill?",
        options: Object.entries(AGENTS).map(([value, { name }]) => ({
          value, label: name, hint: found.includes(value) ? "found" : undefined,
        })),
        initialValues: found,
        required: true,
      }));
    } else if (found.length) {
      agents = found;
    } else {
      throw new Error("no coding agent found; name one with --agent");
    }
  }
  const scope = options.scope ?? (options.interactive
    ? await ask(p.select({
      message: "Where?",
      options: [
        { value: "user", label: "All my projects", hint: "home directory" },
        { value: "project", label: "Only this project", hint: shown(process.cwd()) },
      ],
    }))
    : "user");

  const done = [];
  for (const dir of new Set(agents.map((agent) => target(agent, scope)))) {
    if (!(await allowed(dir, inspect(dir).state, options, "Replace"))) continue;
    write(dir);
    done.push(dir);
  }
  if (!done.length) throw new Stop("Nothing was installed.");
  p.log.success(`Installed rsdd ${VERSION}\n${done.map((dir) => dim(shown(dir))).join("\n")}`);
  p.note(
    [
      `${bold("/rsdd <task>")}           your decisions first, then the code`,
      `${bold("/rsdd <many tasks>")}     independent ones run in parallel`,
      `${bold("/rsdd review")}           decisions in code you already have`,
    ].join("\n"),
    "In your agent",
    { format: (line) => line },
  );
}

function installed(options) {
  const agents = options.agents.length ? options.agents : Object.keys(AGENTS);
  const scopes = options.scope ? [options.scope] : ["user", "project"];
  const dirs = new Set(scopes.flatMap((scope) => agents.map((agent) => target(agent, scope))));
  // Links and foreign directories are only named by install, never searched for.
  return [...dirs].map((dir) => ({ dir, ...inspect(dir) })).filter(({ state }) => ["clean", "changed"].includes(state));
}

async function update(options) {
  const copies = installed(options);
  if (!copies.length) throw new Stop("No installed copy found. Run: npx rsdd install");
  for (const { dir, state, version } of copies) {
    if (version && isNewer(version, VERSION)) {
      p.log.warn(`${shown(dir)} already has the newer ${version}`);
    } else if (version === VERSION && state === "clean") {
      p.log.info(`${shown(dir)} is up to date`);
    } else if (await allowed(dir, state, options, "Replace")) {
      write(dir);
      p.log.success(`${shown(dir)}  ${dim(`${version ?? "?"} → ${VERSION}`)}`);
    }
  }
}

async function uninstall(options) {
  const copies = installed(options);
  if (!copies.length) throw new Stop("No installed copy found.");
  if (options.interactive) {
    const list = copies.map(({ dir }) => shown(dir)).join("\n");
    if (!(await ask(p.confirm({ message: `Remove?\n${list}` })))) throw new Stop("Nothing was changed.");
  }
  for (const { dir, state } of copies) {
    if (!(await allowed(dir, state, options, "Remove"))) continue;
    rmSync(dir, { recursive: true, force: true });
    p.log.success(`Removed ${shown(dir)}`);
  }
}

async function main() {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      agent: { type: "string", short: "a", multiple: true, default: [] },
      global: { type: "boolean", short: "g" },
      project: { type: "boolean", short: "p" },
      yes: { type: "boolean", short: "y" },
      force: { type: "boolean", short: "f" },
      help: { type: "boolean", short: "h" },
      version: { type: "boolean", short: "v" },
    },
  });
  if (values.version) return console.log(VERSION);
  const commands = { install, update, uninstall };
  const [command, ...rest] = positionals;
  if (values.help || !command) return console.log(HELP);
  if (!Object.hasOwn(commands, command) || rest.length) throw new Error(`unknown command: ${positionals.join(" ")}\n\n${HELP}`);
  if (values.global && values.project) throw new Error("choose --global or --project, not both");
  const unknown = values.agent.filter((agent) => !Object.hasOwn(AGENTS, agent));
  if (unknown.length) throw new Error(`unknown agent: ${unknown.join(", ")} (known: ${Object.keys(AGENTS).join(", ")})`);

  p.intro(`${styleText(["bgBlue", "white", "bold"], " rsdd ")} ${dim(VERSION)}`);
  const newest = process.env.RSDD_NO_UPDATE_CHECK ? null : await latestVersion();
  if (newest && isNewer(newest, VERSION)) {
    p.log.warn(`rsdd ${newest} is out. Run: npx rsdd@latest ${command}`);
  }
  await commands[command]({
    agents: values.agent,
    scope: values.global ? "user" : values.project ? "project" : undefined,
    force: values.force,
    interactive: !values.yes && process.stdin.isTTY && process.stdout.isTTY,
  });
  p.outro("We don't want to review code. We want to make decisions.");
}

main().catch((error) => {
  if (error instanceof Stop) return p.outro(error.message);
  console.error(`rsdd: ${error.message}`);
  process.exitCode = 1;
});
