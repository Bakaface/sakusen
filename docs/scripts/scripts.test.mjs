// Tests for the check scripts themselves: a checker that stops detecting problems would pass silently.
// Run with `npm test`; check-config needs the built binary (see binPath in sakusen.mjs).
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { Fail, paths, writeOrCheck } from './sakusen.mjs';

function tempDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'skdocs-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

function write(root, rel, content) {
  fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  fs.writeFileSync(path.join(root, rel), content);
}

const checkConfig = (root) =>
  spawnSync(process.execPath, [path.join(paths.docsDir, 'scripts', 'check-config.mjs'), root], { encoding: 'utf8', cwd: os.tmpdir() });

test('check-config validates marked blocks and reports failures by file:line', (t) => {
  const root = tempDir(t);
  write(
    root,
    'a.md',
    [
      '# Page', //                                 1
      '```yaml sakusen-config', //                  2  valid
      'max_workers: 2',
      '```',
      '```yaml sakusen-config', //                  5  unknown key
      'not_a_key: 1',
      '```',
      '```yaml', //                                 8  unmarked, ignored
      'not_a_key: 1',
      '```',
      '```yaml title="x" sakusen-config', //        11 string workflow reference
      'workflows: [pipeline]',
      '```',
      '',
    ].join('\n'),
  );
  write(
    root,
    'sub/b.mdx',
    [
      '- item', //                                  1
      '', //                                        2
      '  ~~~yaml sakusen-config', //                3  indented ~~~ fence, valid
      '  max_workers: 3',
      '  ~~~',
      '````md', //                                  6  nested inside another fence, ignored
      '```yaml sakusen-config',
      'not_a_key: 1',
      '```',
      '````',
      '',
    ].join('\n'),
  );

  const res = checkConfig(root);
  assert.equal(res.status, 1, res.stderr);
  assert.match(res.stdout, /checked 4 sakusen-config block\(s\)/);
  assert.match(res.stderr, /2 sakusen-config block\(s\) failed validation/);
  assert.match(res.stderr, /a\.md:5\n/);
  assert.match(res.stderr, /a\.md:11\n/);
  assert.doesNotMatch(res.stderr, /a\.md:2\n|b\.mdx/);
});

test('check-config passes on valid blocks and on none', (t) => {
  const root = tempDir(t);
  write(root, 'empty.md', '# Nothing here\n');
  let res = checkConfig(root);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /checked 0 sakusen-config block\(s\)/);

  write(root, 'ok.md', '```yaml sakusen-config\nmax_workers: 2\n```\n');
  res = checkConfig(root);
  assert.equal(res.status, 0, res.stderr);
  assert.match(res.stdout, /checked 1 sakusen-config block\(s\)/);
});

test('check-config rejects a root that is not a directory', (t) => {
  const res = checkConfig(path.join(tempDir(t), 'missing'));
  assert.equal(res.status, 1);
  assert.match(res.stderr, /is not a directory/);
});

test('writeOrCheck reports missing, changed and extra pages at any depth', (t) => {
  const contentDir = tempDir(t);
  const expected = new Map([
    ['gen/a.md', 'a\n'],
    ['gen/b.md', 'b\n'],
    ['single.md', 's\n'],
  ]);
  writeOrCheck(expected, { ownedDir: 'gen', check: false, contentDir });
  writeOrCheck(expected, { ownedDir: 'gen', check: true, contentDir });

  write(contentDir, 'gen/a.md', 'edited\n');
  fs.rmSync(path.join(contentDir, 'gen/b.md'));
  write(contentDir, 'gen/stray.mdx', 'x\n');
  write(contentDir, 'gen/deep/stale.md', 'x\n');
  write(contentDir, 'gen/notes.txt', 'not a page\n');
  write(contentDir, 'other.md', 'not owned\n');

  assert.throws(
    () => writeOrCheck(expected, { ownedDir: 'gen', check: true, contentDir }),
    (err) =>
      err instanceof Fail &&
      /changed: gen\/a\.md/.test(err.message) &&
      /missing: gen\/b\.md/.test(err.message) &&
      /extra: {3}gen\/stray\.mdx/.test(err.message) &&
      /extra: {3}gen\/deep\/stale\.md/.test(err.message) &&
      !/notes\.txt|other\.md/.test(err.message),
  );

  writeOrCheck(expected, { ownedDir: 'gen', check: false, contentDir });
  writeOrCheck(expected, { ownedDir: 'gen', check: true, contentDir });
  assert.equal(fs.existsSync(path.join(contentDir, 'gen/deep')), false);
  assert.equal(fs.existsSync(path.join(contentDir, 'gen/notes.txt')), true);
  assert.equal(fs.existsSync(path.join(contentDir, 'other.md')), true);
});

test('writeOrCheck reports a changed single owned file', (t) => {
  const contentDir = tempDir(t);
  const expected = new Map([['ref/tools.md', 't\n']]);
  writeOrCheck(expected, { check: false, contentDir });
  write(contentDir, 'ref/tools.md', 'edited\n');
  assert.throws(() => writeOrCheck(expected, { check: true, contentDir }), /changed: ref\/tools\.md/);
});
