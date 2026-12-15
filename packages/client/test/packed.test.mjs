import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { existsSync, rmSync } from 'node:fs';
import { mkdir, mkdtemp, readFile, symlink, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { fakeHost } from './machines-host.mjs';

const run = promisify(execFile);

/** @param {unknown} value @returns {value is Record<string, unknown>} */
const isRecord = (value) => typeof value === 'object' && value !== null && !Array.isArray(value);
/** @param {unknown} value @returns {value is unknown[]} */
const isArray = (value) => Array.isArray(value);
/** @param {string} text @returns {unknown} */
const parse = (text) => JSON.parse(text);
const root = join(dirname(fileURLToPath(import.meta.url)), '..');

/** The public names of `@nestlet/client` (`.`), which the machines entry point must not change. */
const rootExports = [
  'InvalidReferenceError',
  'MachineConfigError',
  'MachineError',
  'Network',
  'UnsupportedHostError',
  'createNestletClient',
];

const script = `
import * as root from '@nestlet/client';
import { Machine } from '@nestlet/client/machines';
const socket = process.env.NESTLET_SOCKET;
const caps = await root.createNestletClient({ socketPath: socket }).machines.negotiate();
const machine = await Machine.start('base');
const result = await machine.exec('echo ok');
await machine.destroy();
console.log(JSON.stringify({
  exports: Object.keys(root).sort(),
  systemDisks: caps.systemDisks,
  id: machine.id,
  exitCode: result.exitCode,
  stdout: new TextDecoder().decode(result.stdout),
  state: machine.state,
}));
process.exit(0);
`;

/** @param {string} command */
const found = (command) =>
  [
    ...(process.env.PATH ?? '').split(':').map((dir) => join(dir, command)),
    join(homedir(), '.local/share/mise/shims', command),
  ].find((path) => existsSync(path));

/** Packs the built package and installs it, with its dependencies linked, into a scratch tree. */
async function install() {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-packed-'));
  const { stdout } = await run(
    'npm',
    ['pack', '--json', '--ignore-scripts', '--pack-destination', dir],
    {
      cwd: root,
    },
  );
  const list = parse(stdout);
  assert.ok(isArray(list) && isRecord(list[0]) && isArray(list[0].files));
  const packed = {
    filename: String(list[0].filename),
    files: list[0].files.map((entry) => (isRecord(entry) ? String(entry.path) : '')),
  };
  const target = join(dir, 'node_modules', '@nestlet', 'client');
  await mkdir(target, { recursive: true });
  await run('tar', ['-xzf', join(dir, packed.filename), '-C', target, '--strip-components=1']);
  const manifest = parse(await readFile(join(root, 'package.json'), 'utf8'));
  assert.ok(isRecord(manifest) && isRecord(manifest.dependencies));
  for (const name of Object.keys(manifest.dependencies)) {
    const link = join(dir, 'node_modules', name);
    await mkdir(dirname(link), { recursive: true });
    await symlink(join(root, 'node_modules', name), link);
  }
  const file = join(dir, 'run.mjs');
  await writeFile(file, script);
  return { dir, file, files: packed.files };
}

const installed = await install();
process.on('exit', () => rmSync(installed.dir, { recursive: true, force: true }));

await test('the tarball holds only built output and package metadata', () => {
  const allowed = /^(dist\/.+|package\.json|README(\.md)?|LICENSE(\..+)?)$/;
  const extra = installed.files.filter((path) => !allowed.test(path));
  assert.deepEqual(extra, []);
  assert.ok(installed.files.includes('dist/entry.js'));
  assert.ok(installed.files.includes('dist/entry.d.ts'));
});

await test('this checkout still exports the same names from the root entry', async () => {
  const names = Object.keys(await import('../dist/index.js')).toSorted();
  assert.deepEqual(names, rootExports);
});

for (const runtime of ['node', 'bun']) {
  const executable = runtime === 'node' ? process.execPath : found('bun');
  await test(
    `the packed package works under ${runtime}`,
    { skip: !executable && 'bun is on neither PATH nor the mise shims' },
    async () => {
      if (!executable) return;
      const host = await fakeHost();
      try {
        const { stdout } = await run(executable, [installed.file], {
          cwd: installed.dir,
          env: { ...process.env, NESTLET_SOCKET: host.socket },
        });
        const out = parse(stdout.trim().split('\n').at(-1) ?? '');
        assert.ok(isRecord(out));
        assert.deepEqual(out.exports, rootExports);
        assert.deepEqual(
          { systemDisks: out.systemDisks, exitCode: out.exitCode, stdout: out.stdout },
          { systemDisks: true, exitCode: 3, stdout: 'ok' },
        );
        assert.equal(out.state, 'destroyed');
        assert.equal(host.requests.start.length, 1);
        assert.equal(host.requests.start[0]?.diskId, 'base');
        assert.equal(host.requests.destroy.length, 1);
      } finally {
        await host.close();
      }
    },
  );
}
