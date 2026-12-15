// Volumes on a real host, from the guest's side: the quota holds inside the machine, one
// machine owns a volume at a time, ownership ends on a confirmed stop and when the machine
// crashes, a failed mount leaves nothing, and an image machine (the only kind that can be
// committed) cannot mount one, so a commit can never carry volume data.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { Image, Machine, MachineConfigError, SystemDisk, Volume } from '../../dist/entry.js';

const test = t.test(nodeTest);
const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

/** @param {import('../../dist/entry.js').Machine} machine @param {string} script */
async function sh(machine, script) {
  const result = await machine.exec(['/bin/sh', '-c', script]);
  return { code: result.exitCode, out: text(result.stdout), err: text(result.stderr) };
}

test(
  'volumes are exclusive, durable, bounded and released after a stop or a crash',
  { needs: ['qemus', 'host'] },
  async ({ host }) => {
    process.env.NESTLET_SOCKET = host.socket;
    try {
      const disk = await SystemDisk.open(process.env.NESTLET_SYSTEM_DISK_ID ?? '');
      const name = `vol-${Date.now()}`;
      const boot = (/** @type {string} */ path = '/data') =>
        Machine.builder().system(disk).cpus(1).memoryMiB(512).mount(name, path).start();

      // Creation is bounded by the host: nothing is left behind by a refusal.
      await assert.rejects(Volume.create(`${name}-big`, '100TiB'), { kind: 'resource-exhausted' });
      await assert.rejects(Volume.open(`${name}-big`), { kind: 'not-found' });
      const volume = await Volume.create(name, '16MiB');
      await assert.rejects(Volume.create(name, '16MiB'), { kind: 'already-exists' });
      assert.equal((await Volume.open(name)).mounted, false);

      // The size is a real limit inside the guest, and the data it holds survives the machine.
      const first = await boot();
      assert.equal((await Volume.open(name)).mounted, true);
      assert.equal((await sh(first, 'echo kept > /data/marker && sync')).code, 0);
      const full = await sh(first, 'dd if=/dev/zero of=/data/fill bs=1M count=64 2>&1; sync');
      assert.match(full.out + full.err, /No space left/);
      assert.equal((await sh(first, 'rm /data/fill && cat /data/marker')).out, 'kept');

      // One owner at a time, and a refused second start changes nothing for the first.
      await assert.rejects(boot('/other'), { kind: 'volume-in-use' });
      await assert.rejects(Volume.remove(name), { kind: 'volume-in-use' });
      assert.equal((await sh(first, 'cat /data/marker')).out, 'kept');

      // A confirmed stop releases it; the next owner sees what the first wrote.
      await first.stop();
      assert.equal((await Volume.open(name)).mounted, false);
      const second = await boot();
      assert.equal((await sh(second, 'cat /data/marker')).out, 'kept');
      await second.destroy();
      const third = await boot();
      assert.equal((await sh(third, 'cat /data/marker')).out, 'kept');

      // A machine that dies is noticed and releases the volume without being asked to.
      execFileSync('pkill', ['-9', '-f', name]);
      await assert.rejects(third.exec('true'), { kind: 'failed-precondition' });
      assert.equal((await Volume.open(name)).mounted, false);
      const fourth = await boot();
      assert.equal((await sh(fourth, 'cat /data/marker')).out, 'kept');
      await third.destroy();
      await fourth.destroy();

      // A mount that cannot be made starts nothing and leaves the volume free.
      await assert.rejects(
        Machine.builder().system(disk).mount(`${name}-absent`, '/data').start(),
        { kind: 'not-found' },
      );
      assert.throws(
        () => Machine.builder().system(disk).mount(name, 'relative'),
        MachineConfigError,
      );
      assert.equal((await Volume.open(name)).mounted, false);

      // Image machines take no mounts, so an image committed from one holds no volume data.
      const base = await Image.pull('docker.io/library/busybox:1.37', { platform: 'linux/amd64' });
      await assert.rejects(
        Machine.builder().image(base).mount(name, '/data').start(),
        (error) => error instanceof Error,
      );
      assert.equal((await Volume.open(name)).mounted, false);

      // Removal frees the storage and the name; a handle to the old volume is stale.
      await Volume.remove(volume);
      await assert.rejects(Volume.open(volume), { kind: 'not-found' });
      const again = await Volume.create(name, '16MiB');
      assert.notEqual(again.id, volume.id);
      await assert.rejects(Volume.open(volume), { kind: 'not-found' });
      await Volume.remove(again);
    } finally {
      delete process.env.NESTLET_SOCKET;
    }
  },
);
