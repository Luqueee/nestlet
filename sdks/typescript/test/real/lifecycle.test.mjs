// Cancellation and premature guest exit on a real host with QEMU.
import assert from 'node:assert/strict';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { run } from '../support/real-support.mjs';

const test = t.test(nodeTest);

/** @param {number} ms */
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** @param {() => boolean} done @param {number} ms */
async function until(done, ms) {
  for (let waited = 0; !done() && waited < ms; waited += 250) await sleep(250);
}

test(
  'a guest that powers off on its own leaves a machine that stops, restarts and keeps its disk',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(lab.systemDiskId);
      const machine = await machines.builder().system(disk).start();
      await run(machine, 'echo kept > /root/exit-marker; sync');
      await machine.exec('(sleep 1; poweroff -f) >/dev/null 2>&1 &');
      // An exited VM stays a zombie until the host reaps it, so only time tells.
      await sleep(6000);
      // The host reports a failed precondition, not an internal fault, and seal is no exception.
      await assert.rejects(machine.exec('true'), { kind: 'failed-precondition' });
      await assert.rejects(machine.seal('never-sealed'), { kind: 'failed-precondition' });
      await machine.stop();
      assert.equal(machine.state, 'stopped');
      await machine.restart();
      assert.equal(await run(machine, 'cat /root/exit-marker'), 'kept');
      await machine.destroy();
    } finally {
      await client.close();
    }
  },
);

test(
  'a guest that dies during a command fails that command and can be restarted',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(lab.systemDiskId);
      const machine = await machines.builder().system(disk).start();
      await assert.rejects(machine.exec('poweroff -f; sleep 30'), { kind: 'failed-precondition' });
      await machine.stop();
      await machine.restart();
      assert.equal(await run(machine, 'echo back'), 'back');
      await machine.destroy();
    } finally {
      await client.close();
    }
  },
);

test(
  'cancelling a restart leaves a machine that can still be stopped and restarted',
  { needs: ['lab', 'realClient', 'qemus'] },
  async ({ lab, realClient, qemus }) => {
    const client = await realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(lab.systemDiskId);
      const machine = await machines.builder().system(disk).start();
      await machine.stop();
      const abort = new AbortController();
      const pending = machine.restart({ signal: abort.signal });
      await sleep(1000);
      abort.abort();
      await assert.rejects(pending);
      // The host finishes or abandons the restart on its own; either way one VM at most.
      await sleep(8000);
      assert.ok(qemus.count() <= 1);
      await machine.stop().catch(() => {});
      await machine.restart();
      assert.equal(await run(machine, 'echo ok'), 'ok');
      assert.equal(qemus.count(), 1);
      await machine.destroy();
    } finally {
      await client.close();
    }
  },
);

test(
  'closing the client during start leaves no VM behind',
  { needs: ['lab', 'realClient', 'qemus'] },
  async ({ lab, realClient, qemus }) => {
    const client = await realClient(1);
    const { machines } = client;
    const disk = await machines.openDisk(lab.systemDiskId);
    const outcome = machines
      .builder()
      .system(disk)
      .start()
      .then(
        () => undefined,
        (/** @type {unknown} */ error) => error,
      );
    await sleep(1500);
    // The host stays up: it is the one that must destroy the VM it was starting.
    await client.disconnect();
    assert.ok(await outcome, 'the start was cancelled');
    await until(() => qemus.count() === 0, 20000);
  },
);
