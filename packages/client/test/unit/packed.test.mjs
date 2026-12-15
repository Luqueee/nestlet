import test from 'node:test';
import assert from 'node:assert/strict';
import { rmSync } from 'node:fs';
import { fakeHost } from '../support/machines-host.mjs';
import { found, install, isRecord, parse, run } from '../support/packed-support.mjs';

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

const installed = await install(script);
process.on('exit', () => rmSync(installed.dir, { recursive: true, force: true }));

await test('the tarball holds only built output and package metadata', () => {
  const allowed = /^(dist\/.+|package\.json|README(\.md)?|LICENSE(\..+)?)$/;
  const extra = installed.files.filter((path) => !allowed.test(path));
  assert.deepEqual(extra, []);
  assert.ok(installed.files.includes('dist/entry.js'));
  assert.ok(installed.files.includes('dist/entry.d.ts'));
});

await test('this checkout still exports the same names from the root entry', async () => {
  const names = Object.keys(await import('../../dist/index.js')).toSorted();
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

const lazy = await install(`
import { Machine } from '@nestlet/client/machines';
let field;
try {
  Machine.builder();
} catch (error) {
  field = error.field;
}
console.log(JSON.stringify({ field }));
process.exit(0);
`);
process.on('exit', () => rmSync(lazy.dir, { recursive: true, force: true }));

for (const runtime of ['node', 'bun']) {
  const executable = runtime === 'node' ? process.execPath : found('bun');
  await test(
    `importing the packed entry opens nothing and names the missing socket under ${runtime}`,
    { skip: !executable && 'bun is on neither PATH nor the mise shims' },
    async () => {
      if (!executable) return;
      const env = { ...process.env };
      delete env.NESTLET_SOCKET;
      const { stdout } = await run(executable, [lazy.file], { cwd: lazy.dir, env });
      assert.deepEqual(parse(stdout.trim().split('\n').at(-1) ?? ''), { field: 'NESTLET_SOCKET' });
    },
  );
}
