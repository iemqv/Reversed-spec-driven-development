#!/usr/bin/env node
// Prints one line if a newer rsdd is on npm, otherwise nothing. Asks the
// registry at most once a day, sends nothing but the request itself, and
// never fails loudly. RSDD_NO_UPDATE_CHECK=1 turns it off.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const DAY = 24 * 60 * 60 * 1000;
const REGISTRY = process.env.RSDD_REGISTRY ?? "https://registry.npmjs.org";

export function isNewer(a, b) {
  const parse = (v) => /^(\d+)\.(\d+)\.(\d+)$/.exec(v)?.slice(1).map(Number);
  const [x, y] = [parse(a), parse(b)];
  if (!x || !y) return false;
  const i = x.findIndex((n, k) => n !== y[k]);
  return i >= 0 && x[i] > y[i];
}

export async function latestVersion() {
  const dir = join(process.env.XDG_CACHE_HOME || join(homedir(), ".cache"), "rsdd");
  const file = join(dir, "latest.json");
  try {
    const cached = JSON.parse(readFileSync(file, "utf8"));
    if (Date.now() - cached.checked < DAY) return cached.version;
  } catch {}
  let version = null;
  try {
    const reply = await fetch(`${REGISTRY}/rsdd/latest`, { signal: AbortSignal.timeout(1500) });
    if (reply.ok) version = (await reply.json()).version ?? null;
  } catch {}
  // A failure is remembered too, so that being offline costs time once a day.
  try {
    mkdirSync(dir, { recursive: true });
    writeFileSync(file, JSON.stringify({ checked: Date.now(), version }));
  } catch {}
  return version;
}

const self = fileURLToPath(import.meta.url);
if (process.argv[1] && readFileSync(process.argv[1], "utf8") === readFileSync(self, "utf8")) {
  if (!process.env.RSDD_NO_UPDATE_CHECK) {
    try {
      const current = readFileSync(join(dirname(self), "..", "VERSION"), "utf8").trim();
      const latest = await latestVersion();
      if (latest && isNewer(latest, current)) {
        console.log(`rsdd ${latest} is available (you have ${current}). Update: npx rsdd@latest update`);
      }
    } catch {}
  }
}
