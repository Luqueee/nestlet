// The system disk must contain an agent built from this checkout.
import assert from 'node:assert/strict';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';

const test = t.test(nodeTest);

/** @param {AsyncIterable<Uint8Array>} stream */
async function readOutput(stream) {
  let output = '';
  for await (const chunk of stream) output += new TextDecoder().decode(chunk);
  return output;
}

test(
  'runs a terminal as a guest user and reaps a cancelled process before sealing',
  { needs: ['lab', 'realClient'] },
  async ({ lab, realClient }) => {
    const client = await realClient(1);
    try {
      const disk = await client.machines.openDisk(lab.systemDiskId);
      await using machine = await client.machines
        .builder()
        .system(disk)
        .cpus(2)
        .memoryMiB(1024)
        .start();
      const terminal = await machine.spawn(
        ['/bin/sh', '-c', '/usr/bin/id -u; /usr/bin/stty size'],
        {
          user: 'nobody',
          stdin: true,
          terminal: { rows: 31, cols: 89 },
        },
      );
      const [stdout, stderr, exit] = await Promise.all([
        readOutput(terminal.stdout),
        readOutput(terminal.stderr),
        terminal.exited,
      ]);
      assert.match(stdout, /65534\r?\n31 89\r?\n/);
      assert.equal(stderr, '');
      assert.equal(exit.code, 0);

      const sleeper = await machine.spawn(['/usr/bin/sleep', '300']);
      sleeper.kill();
      await assert.rejects(sleeper.exited);
      const deadline = Date.now() + 5000;
      let exitCode;
      do {
        exitCode = (await machine.exec(['/usr/bin/pgrep', '-x', 'sleep'])).exitCode;
        if (exitCode !== 1) await new Promise((resolve) => setTimeout(resolve, 100));
      } while (exitCode !== 1 && Date.now() < deadline);
      assert.equal(exitCode, 1);
      const sealed = await machine.seal(`process-smoke-${Date.now()}`);
      assert.equal(sealed.parentId, disk.id);
    } finally {
      await client.close();
    }
  },
);
