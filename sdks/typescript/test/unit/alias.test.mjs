import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isRecord, parse, run } from '../support/packed-support.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '../..');
const aliasRoot = join(root, 'alias-client');

/** @param {string} dir @returns {Promise<Record<string, unknown>>} */
async function manifest(dir) {
  const json = parse(await readFile(join(dir, 'package.json'), 'utf8'));
  assert.ok(isRecord(json));
  return json;
}

await test('@nestlet/client re-exports every entry point of nestlet', async () => {
  const main = await manifest(root);
  const alias = await manifest(aliasRoot);
  assert.ok(isRecord(main.exports) && isRecord(alias.exports) && isRecord(alias.dependencies));
  assert.equal(alias.version, main.version);
  assert.equal(alias.dependencies.nestlet, main.version);
  assert.deepEqual(Object.keys(alias.exports), Object.keys(main.exports));

  const dir = await mkdtemp(join(tmpdir(), 'nestlet-alias-'));
  try {
    for (const cwd of [root, aliasRoot]) {
      await run('npm', ['pack', '--ignore-scripts', '--pack-destination', dir], { cwd });
    }
    const modules = join(dir, 'node_modules');
    const targets = [
      [`nestlet-${String(main.version)}.tgz`, join(modules, 'nestlet')],
      [`nestlet-client-${String(alias.version)}.tgz`, join(modules, '@nestlet', 'client')],
    ];
    for (const [file, target] of targets) {
      await mkdir(target, { recursive: true });
      await run('tar', ['-xzf', join(dir, file), '-C', target, '--strip-components=1']);
    }
    await symlink(join(root, 'node_modules'), join(modules, 'nestlet', 'node_modules'));
    const entries = Object.keys(main.exports).map((key) => key.slice(1));
    const script = `
const out = {};
for (const sub of ${JSON.stringify(entries)}) {
  const a = await import('nestlet' + sub);
  const b = await import('@nestlet/client' + sub);
  const names = Object.keys(a).sort();
  out[sub || '.'] = {
    names,
    same: JSON.stringify(names) === JSON.stringify(Object.keys(b).sort()) && names.every((n) => a[n] === b[n]),
  };
}
console.log(JSON.stringify(out));`;
    const { stdout } = await run('node', ['--input-type=module', '-e', script], { cwd: dir });
    const result = parse(stdout.trim());
    assert.ok(isRecord(result));
    for (const [entry, info] of Object.entries(result)) {
      assert.ok(isRecord(info) && Array.isArray(info.names) && info.names.length > 0, entry);
      assert.equal(info.same, true, `${entry} differs`);
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
