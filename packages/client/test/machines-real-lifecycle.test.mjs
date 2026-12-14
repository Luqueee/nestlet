// Cancellation and premature guest exit on a real host with QEMU.
import test from 'node:test';
import assert from 'node:assert/strict';
import { realClient, skip, need, run, qemus } from './real-support.mjs';

/** @param {number} ms */
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** @param {() => boolean} done @param {number} ms */
async function until(done, ms) {
  for (let waited = 0; !done() && waited < ms; waited += 250) await sleep(250);
}

await test(
  'a guest that powers off on its own leaves a machine that stops, restarts and keeps its disk',
  {
    skip,
  },
  async () => {
    const client = realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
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
    assert.equal(qemus(), 0);
  },
);

await test(
  'a guest that dies during a command fails that command and can be restarted',
  {
    skip,
  },
  async () => {
    const client = realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const machine = await machines.builder().system(disk).start();
      await assert.rejects(machine.exec('poweroff -f; sleep 30'), { kind: 'failed-precondition' });
      await machine.stop();
      await machine.restart();
      assert.equal(await run(machine, 'echo back'), 'back');
      await machine.destroy();
    } finally {
      await client.close();
    }
    assert.equal(qemus(), 0);
  },
);

await test(
  'cancelling a restart leaves a machine that can still be stopped and restarted',
  {
    skip,
  },
  async () => {
    const client = realClient(1);
    try {
      const { machines } = client;
      const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const machine = await machines.builder().system(disk).start();
      await machine.stop();
      const abort = new AbortController();
      const pending = machine.restart({ signal: abort.signal });
      await sleep(1000);
      abort.abort();
      await assert.rejects(pending);
      // The host finishes or abandons the restart on its own; either way one VM at most.
      await sleep(8000);
      assert.ok(qemus() <= 1);
      await machine.stop().catch(() => {});
      await machine.restart();
      assert.equal(await run(machine, 'echo ok'), 'ok');
      assert.equal(qemus(), 1);
      await machine.destroy();
    } finally {
      await client.close();
    }
    assert.equal(qemus(), 0);
  },
);

await test('closing the client during start leaves no VM behind', { skip }, async () => {
  const client = realClient(1);
  const { machines } = client;
  const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
  const outcome = machines
    .builder()
    .system(disk)
    .start()
    .then(
      () => undefined,
      (/** @type {unknown} */ error) => error,
    );
  await sleep(1500);
  await client.close();
  assert.ok(await outcome, 'the start was cancelled');
  await until(() => qemus() === 0, 20000);
  assert.equal(qemus(), 0);
});
