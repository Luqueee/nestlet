// Stale handles and ambiguous references against a real host with QEMU.
import assert from 'node:assert/strict';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';

const test = t.test(nodeTest);

test(
  'stale and ambiguous references select nothing on a real host',
  { needs: ['lab', 'realClient', 'qemus'] },
  async ({ lab, realClient, qemus }) => {
    const client = realClient(3);
    try {
      const { machines } = client;
      // A volume created again under a removed name is another volume.
      const first = await machines.createVolume('refs', '32MiB');
      await machines.removeVolume(first);
      const second = await machines.createVolume('refs', '32MiB');
      assert.notEqual(first.id, second.id);
      await assert.rejects(machines.openVolume(first), { kind: 'not-found' });
      assert.equal((await machines.openVolume(second)).id, second.id);
      assert.equal((await machines.openVolume('refs')).id, second.id);
      const disk = await machines.openDisk(lab.systemDiskId);
      await assert.rejects(machines.builder().system(disk).mount(first, '/data').start(), {
        kind: 'not-found',
      });
      assert.equal(qemus.count(), 0, 'a refused mount booted nothing');
      assert.equal((await machines.openVolume(second)).mounted, false);
      await machines.removeVolume(second);

      // A destroyed machine's id goes stale when its name moves on; ID-versus-name ambiguity.
      const old = await machines.builder('web').system(disk).start();
      await old.destroy();
      const web = await machines.builder('web').system(disk).start();
      // The handle itself is terminal; its bare id reaches the host, which finds no such machine.
      await assert.rejects(machines.fork(old), { kind: 'failed-precondition' });
      await assert.rejects(machines.fork(old.id), { kind: 'not-found' });
      const tricky = await machines.builder(web.id).system(disk).start();
      await assert.rejects(machines.fork(web.id), { kind: 'invalid-argument' });
      await assert.rejects(machines.builder('web').system(disk).start(), {
        kind: 'already-exists',
      });
      await tricky.destroy();
      await web.destroy();
    } finally {
      await client.close();
    }
  },
);
