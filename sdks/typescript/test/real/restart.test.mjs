// Restart of a stopped system-disk machine on a real host: the disk survives, memory does not.
import assert from 'node:assert/strict';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { run } from '../support/real-support.mjs';

const test = t.test(nodeTest);

test(
  'a stopped machine keeps its disk and boots it again',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(lab.systemDiskId);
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
  },
);

test(
  'a machine whose owner goes silent is reclaimed by the host, stopped or not',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(2);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(lab.systemDiskId);
      const running = await machines.builder().system(disk).start();
      const stopped = await machines.builder().system(disk).start();
      await stopped.stop();
      // Blocking the event loop leaves the host's keepalive pings unanswered, so it drops the
      // connection and the owner streams on it; the machines are reclaimed within the bound the
      // host advertises (a margin is added for QEMU's exit).
      const { machineLeaseMs } = await machines.negotiate();
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, machineLeaseMs + 2000);
      await assert.rejects(running.exec(['true']));
      await assert.rejects(stopped.restart());
      const after = await machines.builder().system(disk).start();
      await after.destroy();
    } finally {
      await client.close();
    }
  },
);
