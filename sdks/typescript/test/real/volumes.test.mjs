// Directory volumes on a real host, from the guest's side: machines share one directory, a
// read-only mount refuses writes, guest ownership is configurable, checkpoint modes behave as
// requested, image machines see their mounts, and removal keeps the original data.
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { Image, Machine, Snapshot, SystemDisk, Volume } from '../../dist/entry.js';

const test = t.test(nodeTest);
const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

/** @param {import('../../dist/entry.js').Machine} machine @param {string} script */
async function sh(machine, script) {
  const result = await machine.exec(['/bin/sh', '-c', script]);
  return { code: result.exitCode, out: text(result.stdout), err: text(result.stderr) };
}

/** @param {import('../../dist/entry.js').Machine} source @param {string} name */
async function checkCheckpointModes(source, name) {
  const sharedSnapshot = await source.snapshot(`${name}-shared`, {
    memory: true,
    volumeMode: 'shared',
  });
  const sharedRestore = await Machine.restore(sharedSnapshot);
  assert.equal((await sh(source, 'echo shared > /data/marker && sync')).code, 0);
  assert.equal((await sh(sharedRestore, 'cat /data/marker')).out, 'shared');
  await sharedRestore.destroy();
  await Snapshot.remove(sharedSnapshot);

  const copiedSnapshot = await source.snapshot(`${name}-copy`, {
    memory: true,
    volumeMode: 'copy',
  });
  assert.equal((await sh(source, 'echo original > /data/marker && sync')).code, 0);
  const firstRestore = await Machine.restore(copiedSnapshot);
  const secondRestore = await Machine.restore(copiedSnapshot);
  assert.equal((await sh(firstRestore, 'cat /data/marker')).out, 'shared');
  assert.equal((await sh(firstRestore, 'echo private > /data/marker && sync')).code, 0);
  assert.equal((await sh(secondRestore, 'cat /data/marker')).out, 'shared');
  assert.equal((await sh(source, 'cat /data/marker')).out, 'original');
  await firstRestore.destroy();
  await secondRestore.destroy();
  await Snapshot.remove(copiedSnapshot);
}

test(
  'directory volumes are shared, read-only on request, durable and never deleted by removal',
  { needs: ['qemus', 'host', 'ociArchive'] },
  async ({ host, ociArchive }) => {
    process.env.NESTLET_SOCKET = host.socket;
    try {
      const disk = await SystemDisk.open(process.env.NESTLET_SYSTEM_DISK_ID ?? '');
      const name = `vol-${Date.now()}`;
      const boot = (/** @type {string} */ path = '/data') =>
        Machine.builder().system(disk).cpus(1).memoryMiB(512).mount(name, path).start();

      const volume = await Volume.create(name);
      assert.match(volume.path, /^\//);
      await assert.rejects(Volume.create(name), { kind: 'already-exists' });
      assert.equal((await Volume.open(name)).mounted, false);

      // Two machines mount one directory read-write; a write of one reaches the host directory.
      const first = await boot();
      const second = await boot();
      assert.equal((await Volume.open(name)).mounted, true);
      assert.equal((await sh(first, 'echo kept > /data/marker && sync')).code, 0);
      assert.equal((await sh(second, 'cat /data/marker')).out, 'kept');
      assert.equal(readFileSync(`${volume.path}/marker`, 'utf8').trim(), 'kept');
      await assert.rejects(Volume.remove(name), { kind: 'volume-in-use' });
      const mapped = await Machine.builder()
        .system(disk)
        .mount(name, '/mapped', { guestUid: 1001, guestGid: 1001 })
        .start();
      const nonroot = await mapped.exec(
        ['/bin/sh', '-c', 'umask 077; echo owned > /mapped/private; cat /mapped/private'],
        { user: '1001:1001' },
      );
      assert.equal(nonroot.exitCode, 0);
      assert.equal(text(nonroot.stdout), 'owned');
      assert.equal(readFileSync(`${volume.path}/private`, 'utf8').trim(), 'owned');
      await mapped.destroy();

      // A read-only mount refuses every change, and a guest owner shows on the files.
      const readOnly = await Machine.builder()
        .system(disk)
        .cpus(1)
        .memoryMiB(512)
        .mount(name, '/ro', { readOnly: true, guestUid: 1001, guestGid: 1001 })
        .start();
      assert.notEqual((await sh(readOnly, 'echo no > /ro/other')).code, 0);
      assert.equal((await sh(readOnly, 'stat -c %u:%g /ro/marker')).out, '1001:1001');
      assert.equal((await sh(first, 'stat -c %u:%g /data/marker')).out, '0:0');
      await readOnly.destroy();
      await first.destroy();
      await second.destroy();
      assert.equal((await Volume.open(name)).mounted, false);

      // Snapshots and forks of a machine with mounts need an explicit mode.
      const source = await boot();
      await assert.rejects(source.snapshot('v', { memory: true }), { kind: 'invalid-argument' });
      await assert.rejects(source.fork(), { kind: 'invalid-argument' });
      const child = await source.fork({ memory: true, volumeMode: 'copy' });
      assert.equal((await sh(child, 'cat /data/marker')).out, 'kept');
      assert.equal((await sh(child, 'echo child > /data/marker')).code, 0);
      assert.equal((await sh(source, 'cat /data/marker')).out, 'kept');
      await child.destroy();

      await checkCheckpointModes(source, name);
      await source.destroy();

      // A mount that cannot be made starts nothing and leaves the volume free.
      await assert.rejects(
        Machine.builder().system(disk).mount(`${name}-absent`, '/data').start(),
        { kind: 'not-found' },
      );
      await assert.rejects(Machine.builder().system(disk).mount(name, 'relative').start(), {
        kind: 'invalid-argument',
      });
      assert.equal((await Volume.open(name)).mounted, false);

      const base = await Image.load(ociArchive);
      const imageMachine = await Machine.builder().image(base).mount(name, '/data').start();
      assert.equal(text(await imageMachine.files.read('/data/marker')), 'original');
      await imageMachine.files.write('/data/marker', 'image');
      await imageMachine.destroy();
      assert.equal((await Volume.open(name)).mounted, false);

      // Removal unregisters the name and keeps the directory and its data; a handle to the old
      // volume is stale and the name is another volume.
      await Volume.remove(volume);
      assert.equal(readFileSync(`${volume.path}/marker`, 'utf8').trim(), 'image');
      await assert.rejects(Volume.open(volume), { kind: 'not-found' });
      const again = await Volume.create(name);
      assert.notEqual(again.id, volume.id);
      assert.notEqual(again.path, volume.path);
      await Volume.remove(again);

      const external = mkdtempSync(join(tmpdir(), 'nestlet-external-volume-'));
      try {
        writeFileSync(join(external, 'keep'), 'external');
        const supplied = await Volume.create(`${name}-external`, { path: external });
        assert.equal(supplied.path, external);
        const externalMachine = await Machine.builder()
          .system(disk)
          .mount(supplied, '/external')
          .start();
        assert.equal((await sh(externalMachine, 'cat /external/keep')).out, 'external');
        await externalMachine.destroy();
        await Volume.remove(supplied);
        assert.equal(readFileSync(join(external, 'keep'), 'utf8'), 'external');
      } finally {
        rmSync(external, { recursive: true, force: true });
      }
    } finally {
      delete process.env.NESTLET_SOCKET;
    }
  },
);
