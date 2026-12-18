// A machine booted from a local OCI image on a real host. Needs the control guest assets
// (kernel, initramfs with the OCI helper and agent, boot image, blank ext4 qcow2) and the
// OCI fixture archive in NESTLET_OCI_ARCHIVE; no sealed system disk is booted.
import assert from 'node:assert/strict';
import { createServer } from 'node:net';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';

const test = t.test(nodeTest);

const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

/** @param {AsyncIterable<Uint8Array>} stream */
async function readOutput(stream) {
  let output = '';
  for await (const chunk of stream) output += new TextDecoder().decode(chunk);
  return output;
}

test(
  'an image machine forwards a guest service on loopback and releases the port',
  { needs: ['realClient', 'ociArchive'] },
  async ({ realClient, ociArchive }) => {
    const { Network } = await import('../../dist/index.js');
    const client = await realClient(1, { nat: true });
    try {
      const image = await client.machines.loadImage(ociArchive);
      const machine = await client.machines
        .builder()
        .image(image)
        .network(Network.nat())
        .forward(8080)
        .start();
      const endpoint = machine.forward;
      assert.ok(endpoint);
      assert.equal(endpoint.address, '127.0.0.1');
      assert.equal(endpoint.guestPort, 8080);
      const server = machine
        .exec(['/workload', 'serve-http'], { timeoutMs: 12000 })
        .catch(() => {});
      let body;
      const deadline = Date.now() + 8000;
      while (Date.now() < deadline) {
        try {
          const response = await fetch(`http://${endpoint.address}:${endpoint.port}`, {
            signal: AbortSignal.timeout(1000),
          });
          body = await response.text();
          break;
        } catch {
          await new Promise((resolve) => setTimeout(resolve, 100));
        }
      }
      assert.equal(body, '\n');
      await server;
      const process = await machine.spawn(['/workload', 'context'], {
        env: { EXTRA: 'machine-process' },
      });
      const [stdout, stderr, exit] = await Promise.all([
        readOutput(process.stdout),
        readOutput(process.stderr),
        process.exited,
      ]);
      assert.match(stdout, /EXTRA=machine-process/);
      assert.equal(stderr, '');
      assert.equal(exit.code, 0);
      await machine.destroy();
      const listener = createServer();
      await new Promise((resolve, reject) => {
        listener.once('error', reject);
        listener.listen(endpoint.port, endpoint.address, resolve);
      });
      await new Promise((resolve, reject) =>
        listener.close((error) => (error ? reject(error) : resolve())),
      );
    } finally {
      await client.close();
    }
  },
);

test(
  'a machine boots a local image, runs in its root and pins it',
  { needs: ['realClient', 'ociArchive'] },
  async ({ realClient, ociArchive }) => {
    const client = await realClient(2);
    try {
      const { machines } = client;
      const image = await machines.loadImage(ociArchive, { tag: 'fixture:1' });
      const first = await machines.builder().image(image).cpus(1).memoryMiB(512).start();
      const second = await machines.builder().image('fixture:1').start();
      assert.equal(first.imageDigest, image.digest);
      assert.equal(second.imageDigest, image.digest);
      // Commands run inside the image: its own binary, its kept and whited-out files.
      const hello = await first.exec(['/workload', 'explicit', 'argument']);
      assert.equal(hello.exitCode, 0);
      assert.equal(text(hello.stdout), 'oci fixture workload explicit argument');
      // The image's entrypoint is never run by starting.
      assert.equal((await first.exec(['/workload', 'check-no-entrypoint'])).exitCode, 0);
      // Each machine writes to a private layer.
      assert.equal((await first.exec(['/workload', 'write-private'])).exitCode, 0);
      assert.equal((await second.exec(['/workload', 'check-original'])).exitCode, 0);
      // A stopped image machine keeps its private layer and boots it again.
      assert.notEqual((await first.exec(['/workload', 'check-original'])).exitCode, 0);
      await first.stop();
      assert.equal(first.state, 'stopped');
      await first.restart();
      assert.equal(first.state, 'running');
      assert.notEqual((await first.exec(['/workload', 'check-original'])).exitCode, 0);
      assert.equal((await first.exec(['/workload', 'check-no-entrypoint'])).exitCode, 0);
      // The image cannot be deleted while a machine runs it.
      await assert.rejects(machines.removeImage(image.digest), { kind: 'image-in-use' });
      await assert.rejects(first.seal('nope'), { kind: 'unsupported-for-image-machines' });
      await first.destroy();
      await second.destroy();
      assert.equal((await machines.removeImage(image.digest)).contentDeleted, true);
    } finally {
      await client.close();
    }
  },
);
