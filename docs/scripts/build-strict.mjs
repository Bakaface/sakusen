// Runs `astro build` and fails on a nonzero exit or any [WARN] line, which astro alone does not,
// then checks the sidebar groups the folder layout should produce and the LLM outputs (llms.txt, per-page Markdown).
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { paths } from './sakusen.mjs';

const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;
const warnings = [];

const astro = spawn(path.join(paths.docsDir, 'node_modules', '.bin', 'astro'), ['build'], {
  cwd: paths.docsDir,
  stdio: ['ignore', 'pipe', 'pipe'],
});
const spawned = new Promise((resolve) => {
  astro.on('spawn', () => resolve(true));
  astro.on('error', (err) => {
    console.error(`cannot run astro: ${err.message}; run npm ci in docs/`);
    resolve(false);
  });
});

const watch = (stream, sink) =>
  new Promise((resolve) => {
    readline.createInterface({ input: stream }).on('line', (line) => {
      sink.write(line + '\n');
      const plain = line.replace(ANSI, '');
      if (/\[WARN\]/.test(plain)) warnings.push(plain);
    }).on('close', resolve);
  });

// Each top-level group in order, with the folder subgroups it must hold.
const SIDEBAR = [
  ['Tutorials', []],
  ['Guides', ['agents', 'workflows']],
  ['Concepts', []],
  ['Reference', ['cli', 'config']],
  ['Project', []],
];

function sidebarProblems() {
  const page = path.join(paths.docsDir, 'dist', 'start', 'index.html');
  if (!fs.existsSync(page)) return [`astro build produced no ${path.relative(paths.docsDir, page)}`];
  const labels = [...fs.readFileSync(page, 'utf8').matchAll(/<span class="large"[^>]*>([^<]*)<\/span>/g)].map((m) => m[1]);
  const top = SIDEBAR.map(([label]) => labels.indexOf(label));
  if (top.includes(-1) || top.some((at, i) => i > 0 && at <= top[i - 1])) {
    return [`sidebar groups are ${JSON.stringify(labels)}; expected ${SIDEBAR.map(([l]) => l).join(', ')} in that order`];
  }
  const problems = [];
  SIDEBAR.forEach(([label, subs], i) => {
    const inside = labels.slice(top[i] + 1, top[i + 1] ?? labels.length);
    for (const sub of subs) if (!inside.includes(sub)) problems.push(`sidebar group ${label} has no ${sub} subgroup`);
  });
  return problems;
}

if (await spawned) {
  const [code] = await Promise.all([
    new Promise((resolve) => astro.on('close', resolve)),
    watch(astro.stdout, process.stdout),
    watch(astro.stderr, process.stderr),
  ]);

  const problems = [];
  if (code !== 0) problems.push(`astro build exited ${code}`);
  if (warnings.length) problems.push(`astro build printed ${warnings.length} warning(s):`, ...warnings.map((w) => `  ${w}`));
  if (!problems.length) {
    const dist = (file) => path.join(paths.docsDir, 'dist', file);
    for (const file of ['index.html', 'llms.txt', 'llms-full.txt', 'index.md', 'start/install.md']) {
      if (!fs.existsSync(dist(file))) problems.push(`astro build produced no dist/${file}`);
    }
    if (fs.existsSync(dist('llms.txt'))) {
      const llms = fs.readFileSync(dist('llms.txt'), 'utf8');
      if (!llms.startsWith('# Sakusen')) problems.push('dist/llms.txt does not start with "# Sakusen"');
      const example = llms.match(/https:\/\/sakusen\.pages\.dev\/(\S+\.md)\b/);
      if (!example) problems.push('dist/llms.txt gives no example .md URL');
      else if (!fs.existsSync(dist(example[1]))) problems.push(`dist/llms.txt points at ${example[0]}, which the build did not produce`);
    }
    if (fs.existsSync(dist('start/install.md'))) {
      const source = fs.readFileSync(path.join(paths.docsDir, 'src', 'content', 'docs', 'start', 'install.md'), 'utf8');
      const title = source.match(/^title: (.*)$/m)?.[1];
      const body = source.replace(/^---\n[\s\S]*?\n---\n/, '').trim();
      const served = fs.readFileSync(dist('start/install.md'), 'utf8');
      if (!served.startsWith(`# ${title}\n\n`) || !body || !served.includes(body)) {
        problems.push("dist/start/install.md does not hold the page's title and Markdown source");
      }
    }
    problems.push(...sidebarProblems());
  }
  if (problems.length) console.error('\n' + problems.join('\n'));
  process.exitCode = problems.length ? 1 : 0;
} else {
  process.exitCode = 1;
}
