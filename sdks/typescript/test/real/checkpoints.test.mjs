// Snapshots and restores on a real host.
import assert from 'node:assert/strict';
import { existsSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { run } from '../support/real-support.mjs';

const test = t.test(nodeTest);

test(
  'restores a snapshot: memory and processes survive, restores are independent',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(3);
    try {
      assert.equal((await client.machines.negotiate()).memoryCheckpoint, true);
      const disk = await client.machines.openDisk(lab.systemDiskId);
      await using source = await client.machines
        .builder()
        .system(disk)
        .cpus(2)
        .memoryMiB(1024)
        .start();
      await run(source, 'echo before > /dev/shm/value && sync');
      const pid = await run(source, 'nohup sleep 3600 >/dev/null 2>&1 & echo $!');
      const bootId = await run(source, 'cat /proc/sys/kernel/random/boot_id');
      const snapshot = await source.snapshot(`sdk-snapshot-${Date.now()}`, { memory: true });
      assert.equal(snapshot.containsMemory, true);
      await run(source, 'echo after > /dev/shm/value');
      await using first = await client.machines.restore(snapshot);
      await using second = await client.machines.restore(snapshot);
      assert.equal(typeof first.restored?.clockRefreshed, 'boolean');
      for (const machine of [first, second]) {
        assert.equal(await run(machine, 'cat /dev/shm/value'), 'before');
        assert.equal(await run(machine, `test -d /proc/${pid} && echo alive`), 'alive');
        assert.equal(await run(machine, 'cat /proc/sys/kernel/random/boot_id'), bootId);
      }
      await run(first, 'echo first > /dev/shm/value');
      assert.equal(await run(second, 'cat /dev/shm/value'), 'before');
      assert.equal(await run(source, 'cat /dev/shm/value'), 'after');
      await client.machines.removeSnapshot(snapshot);
      assert.equal(first.state, 'running');
    } finally {
      await client.close();
    }
  },
);

test(
  'an interrupted snapshot leaves the source running and nothing behind; removing a snapshot keeps its restores',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    /** @param {string} dir */
    const files = (dir) =>
      existsSync(join(client.storePath, dir)) ? readdirSync(join(client.storePath, dir)) : [];
    const client = await realClient(3);
    try {
      const disk = await client.machines.openDisk(lab.systemDiskId);
      const source = await client.machines.builder().system(disk).cpus(2).memoryMiB(1024).start();
      await run(source, 'echo before > /dev/shm/value && echo disk > /root/disk && sync');
      // One millisecond cannot cover a pause, a capture and a memory save.
      await assert.rejects(source.snapshot('late', { memory: true, timeoutMs: 1 }));
      assert.deepEqual(files('snapshots'), [], 'a failed snapshot left files');
      await assert.rejects(client.machines.openSnapshot('late'), { kind: 'not-found' });
      // The source recovered: it runs, keeps its RAM and can write.
      assert.equal(await run(source, 'cat /dev/shm/value'), 'before');
      await run(source, 'echo after > /root/disk && sync');
      // The name is free and the next snapshot works.
      const snapshot = await source.snapshot('late', { memory: true });
      const restored = await client.machines.restore(snapshot);
      assert.equal(await run(restored, 'cat /dev/shm/value'), 'before');
      // Identity that a restore shares with its source is reported, not hidden.
      assert.ok(restored.restored?.sharedIdentity.includes('machine-id'));
      assert.equal(
        await run(restored, 'cat /etc/machine-id'),
        await run(source, 'cat /etc/machine-id'),
      );
      // A restore writes to its own disk: neither the source nor the snapshot see it.
      await run(restored, 'echo restored > /root/disk && sync');
      assert.equal(await run(source, 'cat /root/disk'), 'after');
      // Removing the snapshot frees its files but not the machines restored from it.
      await client.machines.removeSnapshot(snapshot);
      assert.deepEqual(files('snapshots'), []);
      await assert.rejects(client.machines.restore('late'), { kind: 'not-found' });
      assert.equal(await run(restored, 'cat /dev/shm/value'), 'before');
      assert.equal(await run(restored, 'cat /root/disk'), 'restored');
    } finally {
      await client.close();
    }
  },
);
