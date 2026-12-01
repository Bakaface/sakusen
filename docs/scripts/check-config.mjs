// Runs every ```yaml sakusen-config block through `sakusen validate --file-only`, each as the
// .sakusen.yml of an empty project with an empty HOME.
// Usage: node scripts/check-config.mjs [root]   (root defaults to src/content/docs)
import fs from 'node:fs';
import path from 'node:path';
import { Fail, binPath, main, paths, run, withSandbox } from './sakusen.mjs';

function* walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) yield* walk(full);
    else if (/\.mdx?$/.test(entry.name)) yield full;
  }
}

function* blocks(text) {
  const lines = text.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const open = lines[i].match(/^(\s*)(`{3,}|~{3,})\s*(\S+)?(.*)$/);
    if (!open) continue;
    const [, indent, fence, lang, meta] = open;
    const close = new RegExp(`^\\s*${fence[0] === '`' ? '`' : '~'}{${fence.length},}\\s*$`);
    let end = i + 1;
    while (end < lines.length && !close.test(lines[end])) end++;
    if (lang === 'yaml' && meta.split(/\s+/).includes('sakusen-config')) {
      const body = lines.slice(i + 1, end).map((l) => (l.startsWith(indent) ? l.slice(indent.length) : l.trimStart()));
      yield { line: i + 1, body: body.join('\n') + '\n' };
    }
    i = end;
  }
}

const display = (file) => {
  const rel = path.relative(process.cwd(), file);
  return rel.startsWith('..') ? file : rel;
};

await main(async () => {
  binPath();
  const root = path.resolve(process.argv[2] ?? paths.contentDir);
  if (!fs.statSync(root, { throwIfNoEntry: false })?.isDirectory()) throw new Fail(`${root} is not a directory`);
  let checked = 0;
  let failed = 0;
  for (const file of walk(root)) {
    for (const block of blocks(fs.readFileSync(file, 'utf8'))) {
      checked++;
      await withSandbox(async (dir) => {
        const project = path.join(dir, 'project');
        const home = path.join(dir, 'home');
        fs.mkdirSync(project);
        fs.mkdirSync(home);
        fs.writeFileSync(path.join(project, '.sakusen.yml'), block.body);
        const res = run(home, ['validate', '--file-only'], { cwd: project });
        if (res.error) throw res.error;
        if (res.status !== 0) {
          failed++;
          console.error(`${display(file)}:${block.line}\n${res.stderr.trimEnd()}\n`);
        }
      });
    }
  }
  console.log(`checked ${checked} sakusen-config block(s)`);
  if (failed) {
    console.error(`${failed} sakusen-config block(s) failed validation`);
    process.exitCode = 1;
  }
});
