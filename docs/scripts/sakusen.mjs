// Shared helpers for the scripts that drive the built sakusen binary as a black box.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const docsDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const repoRoot = path.resolve(docsDir, '..');

export const paths = {
  docsDir,
  repoRoot,
  contentDir: path.join(docsDir, 'src', 'content', 'docs'),
};

// A failure with a message for the user; `main` prints it and exits 1 after cleanup has run.
export class Fail extends Error {}

export async function main(fn) {
  try {
    await fn();
  } catch (err) {
    console.error(err instanceof Fail ? err.message : err);
    process.exitCode = 1;
  }
}

export function binPath() {
  const bin = path.resolve(repoRoot, process.env.SAKUSEN_BIN || 'target/debug/sakusen');
  if (!fs.existsSync(bin)) {
    throw new Fail(`sakusen binary not found at ${bin}; build it with cargo build -p sakusen or set SAKUSEN_BIN`);
  }
  return bin;
}

export function sandboxEnv(home) {
  return { ...process.env, NO_COLOR: '1', HOME: home, XDG_CONFIG_HOME: '' };
}

// argv0 keeps `Usage:` lines reading `sakusen` whatever the binary file is called.
function spawnOpts(home, opts) {
  return { argv0: 'sakusen', stdio: 'pipe', env: sandboxEnv(home), cwd: home, ...opts };
}

export function run(home, args, opts = {}) {
  return spawnSync(binPath(), args, { encoding: 'utf8', ...spawnOpts(home, opts) });
}

export function start(home, args, opts = {}) {
  return spawn(binPath(), args, spawnOpts(home, opts));
}

// Short prefix: macOS caps a unix socket path at 104 bytes and the daemon's socket lives under HOME.
export async function withSandbox(fn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'skdocs-'));
  try {
    return await fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function* pages(dir, rel = '') {
  for (const entry of fs.readdirSync(path.join(dir, rel), { withFileTypes: true })) {
    const child = path.join(rel, entry.name);
    if (entry.isDirectory()) yield* pages(dir, child);
    else if (/\.mdx?$/.test(entry.name)) yield child;
  }
}

/**
 * Writes `expected` (content-relative path → content) or, in check mode, compares it with the tree.
 * `ownedDir` (content-relative) is owned entirely: any other `.md`/`.mdx` under it, at any depth, is stale.
 */
export function writeOrCheck(expected, { ownedDir, check, contentDir = paths.contentDir }) {
  const abs = (rel) => path.join(contentDir, rel);
  const extra = [];
  if (ownedDir && fs.existsSync(abs(ownedDir))) {
    for (const rel of pages(abs(ownedDir))) {
      const full = path.join(ownedDir, rel);
      if (!expected.has(full)) extra.push(full);
    }
  }

  if (!check) {
    for (const [rel, content] of expected) {
      fs.mkdirSync(path.dirname(abs(rel)), { recursive: true });
      fs.writeFileSync(abs(rel), content);
    }
    for (const rel of extra) {
      fs.rmSync(abs(rel));
      for (let dir = path.dirname(rel); dir !== ownedDir && fs.readdirSync(abs(dir)).length === 0; dir = path.dirname(dir)) {
        fs.rmdirSync(abs(dir));
      }
    }
    return;
  }

  const problems = extra.map((rel) => `extra:   ${rel}`);
  for (const [rel, content] of expected) {
    if (!fs.existsSync(abs(rel))) problems.push(`missing: ${rel}`);
    else if (fs.readFileSync(abs(rel), 'utf8') !== content) problems.push(`changed: ${rel}`);
  }
  if (problems.length) {
    const list = problems.sort().map((p) => `  ${p}`).join('\n');
    throw new Fail(`Generated pages are out of date:\n${list}\nrun "npm run gen" in docs/ and commit the result`);
  }
}
