// The packed package against a real host with QEMU, under Node and Bun: the machines entry
// point over NESTLET_SOCKET, async disposal and typed sizes. The lease client has its own real
// smoke in packed-kvm.mjs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { rmSync } from 'node:fs';
import { skip, need, startHost, qemus } from './real-support.mjs';
import { found, install, isRecord, parse, run } from './packed-support.mjs';

const script = `
import { Machine, Volume } from '@nestlet/client/machines';
const text = (bytes) => new TextDecoder().decode(bytes);
const disk = process.env.DISK;
const volume = await Volume.create('packed-data', '32MiB');
let kept;
{
  await using machine = await Machine.start(disk, {
    cpus: 1,
    memory: '1GiB',
    mounts: [{ volume, path: '/data' }],
  });
  kept = machine;
  await machine.exec('echo in-volume > /data/note && sync');
  const note = text(await machine.files.read('/data/note'));
  var inside = { id: machine.id, note, state: machine.state };
}
let thrown;
try {
  await using machine = await Machine.builder().system(disk).memory('512MiB').start();
  thrown = machine;
  throw new Error('leave the scope early');
} catch {}
await Volume.remove(volume);
console.log(JSON.stringify({
  inside,
  after: kept.state,
  afterThrow: thrown.state,
  anonymous: kept.name === undefined || kept.name === '',
}));
process.exit(0);
`;

const installed = await install(script);
process.on('exit', () => rmSync(installed.dir, { recursive: true, force: true }));

for (const runtime of ['node', 'bun']) {
  const executable = runtime === 'node' ? process.execPath : found('bun');
  await test(
    `the packed package starts, uses and disposes real machines under ${runtime}`,
    { skip: skip || (!executable && 'bun is on neither PATH nor the mise shims') },
    async () => {
      if (!executable) return;
      const host = await startHost(2);
      try {
        const { stdout } = await run(executable, [installed.file], {
          cwd: installed.dir,
          env: {
            ...process.env,
            NESTLET_SOCKET: host.socket,
            DISK: need('NESTLET_SYSTEM_DISK_ID'),
          },
          timeout: 240_000,
        });
        const out = parse(stdout.trim().split('\n').at(-1) ?? '');
        assert.ok(isRecord(out) && isRecord(out.inside));
        assert.equal(out.inside.note, 'in-volume\n');
        assert.equal(out.inside.state, 'running');
        // Leaving the scope, normally or by an exception, destroys the machine.
        assert.equal(out.after, 'destroyed');
        assert.equal(out.afterThrow, 'destroyed');
        assert.equal(out.anonymous, true);
      } finally {
        await host.close();
      }
      assert.equal(qemus(), 0, 'no QEMU process outlives the host');
    },
  );
}
