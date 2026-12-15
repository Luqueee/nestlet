// A machine booted from a local OCI image on a real host. Needs the control guest assets
// (kernel, initramfs with the OCI helper and agent, boot image, blank ext4 qcow2) and the
// OCI fixture archive in NESTLET_OCI_ARCHIVE; no sealed system disk is booted.
import assert from 'node:assert/strict';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';

const test = t.test(nodeTest);

const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

test(
  'a machine boots a local image, runs in its root and pins it',
  { needs: ['realClient', 'ociArchive'] },
  async ({ realClient, ociArchive }) => {
    const client = realClient(2);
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
