import test from 'node:test';
import assert from 'node:assert/strict';
import { rmSync } from 'node:fs';
import { fakeHost } from '../support/machines-host.mjs';
import { found, install, isRecord, parse, run } from '../support/packed-support.mjs';

/** The public machine and compatibility entry points needed by the examples. */
const rootExports = [
  'Image',
  'Machine',
  'Network',
  'Snapshot',
  'SystemDisk',
  'Volume',
  'createNestletClient',
];

const script = `
import * as root from '@nestlet/client';
import { Machine } from '@nestlet/client/machines';
import { createMachineGrpcClient } from '@nestlet/client/grpc';
const socket = process.env.NESTLET_SOCKET;
const caps = await root.createNestletClient({ socketPath: socket }).machines.negotiate();
const grpcCaps = await createMachineGrpcClient(socket).negotiateCapabilities({});
const machine = await Machine.start('base');
const result = await machine.exec('echo ok');
await machine.destroy();
console.log(JSON.stringify({
  exports: Object.keys(root).sort(),
  systemDisks: caps.systemDisks,
  grpcSystemDisks: grpcCaps.systemDisks,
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

await test('the root entry exports the machine and compatibility APIs', async () => {
  const names = Object.keys(await import('../../dist/index.js'));
  for (const name of rootExports) assert.ok(names.includes(name), `missing ${name}`);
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
        assert.ok(Array.isArray(out.exports));
        for (const name of rootExports) assert.ok(out.exports.includes(name), `missing ${name}`);
        assert.deepEqual(
          {
            systemDisks: out.systemDisks,
            grpcSystemDisks: out.grpcSystemDisks,
            exitCode: out.exitCode,
            stdout: out.stdout,
          },
          { systemDisks: true, grpcSystemDisks: true, exitCode: 3, stdout: 'ok' },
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
import { Machine } from '@nestlet/client';
const plan = Machine.builder().system('base');
console.log(JSON.stringify({ start: typeof plan.start }));
`);
process.on('exit', () => rmSync(lazy.dir, { recursive: true, force: true }));

for (const runtime of ['node', 'bun']) {
  const executable = runtime === 'node' ? process.execPath : found('bun');
  await test(
    `importing and building a packed machine opens nothing under ${runtime}`,
    { skip: !executable && 'bun is on neither PATH nor the mise shims' },
    async () => {
      if (!executable) return;
      const env = { ...process.env };
      delete env.NESTLET_SOCKET;
      const { stdout } = await run(executable, [lazy.file], { cwd: lazy.dir, env, timeout: 5000 });
      assert.deepEqual(parse(stdout.trim().split('\n').at(-1) ?? ''), { start: 'function' });
    },
  );
}
