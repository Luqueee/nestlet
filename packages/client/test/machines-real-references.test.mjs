// Stale handles and ambiguous references against a real host with QEMU.
import test from 'node:test';
import assert from 'node:assert/strict';
import { realClient, skip, need, qemus } from './real-support.mjs';

await test('stale and ambiguous references select nothing on a real host', { skip }, async () => {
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
    const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
    await assert.rejects(machines.builder().system(disk).mount(first, '/data').start(), {
      kind: 'not-found',
    });
    assert.equal(qemus(), 0, 'a refused mount booted nothing');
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
  assert.equal(qemus(), 0, 'no QEMU process outlives the client');
});
