// Commands and files on a real host with QEMU.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { realClient, skip, need, run, qemus } from './real-support.mjs';

const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes);
const sha = (/** @type {Uint8Array} */ bytes) => createHash('sha256').update(bytes).digest('hex');

await test(
  'commands keep argv literal, report status and streams, and honour their bounds',
  { skip },
  async () => {
    const client = realClient(1);
    try {
      const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const machine = await client.machines.builder().system(disk).start();

      const literal = await machine.exec(['echo', '$HOME; $(id) `id` *']);
      assert.equal(text(literal.stdout), '$HOME; $(id) `id` *\n');
      assert.equal(text((await machine.exec('echo $((20 + 22))')).stdout), '42\n');

      const failed = await machine.exec('echo out; echo err >&2; exit 7');
      assert.equal(failed.exitCode, 7);
      assert.equal(text(failed.stdout), 'out\n');
      assert.equal(text(failed.stderr), 'err\n');
      assert.equal((await machine.exec('kill -9 $$')).signal, 9);

      const capped = await machine.exec('head -c 100000 /dev/zero | tr "\\0" a; echo done >&2', {
        maxOutputBytes: 1000,
      });
      assert.equal(capped.stdout.length, 1000);
      assert.equal(capped.stdoutTruncated, true);
      assert.equal(capped.stderrTruncated, false);
      assert.equal(text(capped.stderr), 'done\n');

      // A command past its timeout is stopped, not left running, and the machine stays usable.
      await assert.rejects(machine.exec('sleep 300', { timeoutMs: 1500 }), {
        kind: 'deadline-exceeded',
      });
      assert.equal((await machine.exec(['pgrep', '-x', 'sleep'])).exitCode, 1);
      assert.equal(text((await machine.exec('echo alive')).stdout), 'alive\n');
    } finally {
      await client.close();
    }
    assert.equal(qemus(), 0, 'no QEMU process outlives the client');
  },
);

await test(
  'files round trip binary data and refuse every way out of the root',
  { skip },
  async () => {
    const client = realClient(1);
    const scratch = mkdtempSync(join(tmpdir(), 'nestlet-files-'));
    try {
      const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const machine = await client.machines.builder().system(disk).start();

      // Every byte value, and more than three chunks.
      const blob = new Uint8Array(randomBytes(3 * 1024 * 1024 + 4099));
      blob.set(Array.from({ length: 256 }, (_, n) => n));
      const written = await machine.files.write('/root/blob', blob, { mode: 0o600 });
      assert.equal(written.sizeBytes, blob.length);
      assert.equal(
        (await run(machine, 'sha256sum /root/blob')).split(' ')[0],
        sha(blob),
        'the guest sees the bytes that were sent',
      );
      assert.equal(await run(machine, 'stat -c %a /root/blob'), '600');
      assert.equal(sha(await machine.files.read('/root/blob')), sha(blob));

      await machine.files.write('/root/text', 'héllo\n');
      assert.equal(text(await machine.files.read('/root/text')), 'héllo\n');
      await machine.files.write('/root/text', 'replaced');
      assert.equal(
        await run(machine, 'cat /root/text; ls -A /root | grep -c nestlet-write || true'),
        'replaced0',
      );

      const local = join(scratch, 'upload.bin');
      writeFileSync(local, blob);
      assert.equal((await machine.files.upload(local, '/root/uploaded')).sizeBytes, blob.length);
      assert.equal(sha(await machine.files.read('/root/uploaded')), sha(blob));

      // Bounds and missing paths.
      await assert.rejects(machine.files.read('/root/blob', { maxBytes: 1000 }), {
        kind: 'file-too-large',
      });
      await assert.rejects(machine.files.read('/root/none'), { kind: 'file-not-found' });
      await assert.rejects(machine.files.write('/root/no/such/dir/f', 'x'), {
        kind: 'file-not-found',
      });
      await assert.rejects(machine.files.read('/root'), { kind: 'invalid-argument' });

      // Links that leave the root, or that are the target, change nothing.
      const before = await run(machine, 'cat /etc/hostname');
      await run(machine, 'ln -s /etc/hostname /root/abs; ln -s /etc /root/etc-link');
      await assert.rejects(machine.files.read('/root/abs'), { kind: 'path-escape' });
      await assert.rejects(machine.files.write('/root/abs', 'overwritten'), {
        kind: 'path-escape',
      });
      await assert.rejects(machine.files.write('/root/etc-link/new', 'x'), { kind: 'path-escape' });
      await assert.rejects(machine.files.read('/root/../../etc/hostname'), { kind: 'path-escape' });
      assert.equal(await run(machine, 'cat /etc/hostname'), before);
      assert.equal((await machine.exec('test -e /etc/new')).exitCode, 1);
      assert.equal(await run(machine, 'readlink /root/abs'), '/etc/hostname');
    } finally {
      rmSync(scratch, { recursive: true, force: true });
      await client.close();
    }
    assert.equal(qemus(), 0, 'no QEMU process outlives the client');
  },
);

await test(
  'files of a machine booted from an image live in the image root, not in the guest',
  { skip: skip || (process.env.NESTLET_OCI_ARCHIVE ? false : 'NESTLET_OCI_ARCHIVE is not set') },
  async () => {
    const client = realClient(1);
    try {
      const image = await client.machines.loadImage(need('NESTLET_OCI_ARCHIVE'));
      const machine = await client.machines.builder().image(image).start();
      // The image's own binary exists only in its root; the guest that hosts it has none.
      assert.deepEqual(
        [...(await machine.files.read('/workload')).subarray(1, 4)],
        [0x45, 0x4c, 0x46],
      );
      await machine.files.write('/note', 'kept in the image root');
      assert.equal(text(await machine.files.read('/note')), 'kept in the image root');
      await assert.rejects(machine.files.read('/nothing-here'), { kind: 'file-not-found' });
      await assert.rejects(machine.files.read('/../etc/passwd'), { kind: 'path-escape' });
      await assert.rejects(machine.files.write('/workload/x', 'y'), { kind: 'invalid-argument' });
    } finally {
      await client.close();
    }
    assert.equal(qemus(), 0, 'no QEMU process outlives the client');
  },
);
