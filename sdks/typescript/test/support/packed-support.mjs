// Packs and installs the built package into a scratch tree, for the packed-package tests.
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, symlink, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';

export const run = promisify(execFile);

/** @param {unknown} value @returns {value is Record<string, unknown>} */
export const isRecord = (value) =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
/** @param {unknown} value @returns {value is unknown[]} */
const isArray = (value) => Array.isArray(value);
/** @param {string} text @returns {unknown} */
export const parse = (text) => JSON.parse(text);
const root = join(dirname(fileURLToPath(import.meta.url)), '../..');
// On Windows `npm` is a script that `execFile` cannot start, so Node runs npm itself.
const [npm, ...npmArgs] =
  process.platform === 'win32'
    ? [process.execPath, join(dirname(process.execPath), 'node_modules/npm/bin/npm-cli.js')]
    : ['npm'];

/** @param {string} command */
export const found = (command) =>
  [
    ...(process.env.PATH ?? '').split(':').map((dir) => join(dir, command)),
    join(homedir(), '.local/share/mise/shims', command),
  ].find((path) => existsSync(path));

/**
 * Packs the built package and installs it, with its dependencies linked, into a scratch tree.
 * @param {string} script
 */
export async function install(script) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-packed-'));
  const { stdout } = await run(
    npm,
    [...npmArgs, 'pack', '--json', '--ignore-scripts', '--pack-destination', dir],
    { cwd: root },
  );
  const list = parse(stdout);
  assert.ok(isArray(list) && isRecord(list[0]) && isArray(list[0].files));
  const packed = {
    filename: String(list[0].filename),
    files: list[0].files.map((entry) => (isRecord(entry) ? String(entry.path) : '')),
  };
  const target = join(dir, 'node_modules', 'nestlet');
  await mkdir(target, { recursive: true });
  await run('tar', ['-xzf', join(dir, packed.filename), '-C', target, '--strip-components=1']);
  const manifest = parse(await readFile(join(root, 'package.json'), 'utf8'));
  assert.ok(isRecord(manifest) && isRecord(manifest.dependencies));
  for (const name of Object.keys(manifest.dependencies)) {
    const link = join(dir, 'node_modules', name);
    await mkdir(dirname(link), { recursive: true });
    // A junction needs no privilege on Windows; other systems ignore the type.
    await symlink(join(root, 'node_modules', name), link, 'junction');
  }
  const file = join(dir, 'run.ts');
  await writeFile(file, script);
  return { dir, file, files: packed.files };
}
