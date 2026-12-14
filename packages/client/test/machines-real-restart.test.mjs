// Restart of a stopped system-disk machine on a real host: the disk survives, memory does not.
import test from 'node:test';
import assert from 'node:assert/strict';
import { realClient, skip, need, run, qemus } from './real-support.mjs';

await test('a stopped machine keeps its disk and boots it again', { skip }, async () => {
  const client = realClient(1);
  try {
    const { machines } = client;
    const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
    const machine = await machines.builder().system(disk).start();
    await run(machine, 'echo kept > /root/restart-marker; echo $$ > /run/restart-pid; sync');
    const bootId = await run(machine, 'cat /proc/sys/kernel/random/boot_id');
    await machine.stop();
    assert.equal(machine.state, 'stopped');
    await machine.restart();
    assert.equal(machine.state, 'running');
    assert.equal(await run(machine, 'cat /root/restart-marker'), 'kept');
    assert.notEqual(await run(machine, 'cat /proc/sys/kernel/random/boot_id'), bootId);
    // The same machine stops and restarts again.
    await machine.stop();
    await machine.restart();
    assert.equal(await run(machine, 'cat /root/restart-marker'), 'kept');
    await machine.destroy();
  } finally {
    await client.close();
  }
  assert.equal(qemus(), 0);
});
