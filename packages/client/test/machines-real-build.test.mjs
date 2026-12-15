// Image builds on a real host: BuildKit in the isolated build VM. Opt in like
// machines-real.test.mjs, plus NESTLET_BUILD_DISK_ID (a disk built by build-builder.sh in the
// system disk store) and network access to pull docker.io/library/busybox. The assets must be
// the ones that boot OCI images (kernel, initramfs and boot image of the guest-oci pipeline).
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { startHost, skip, env, qemus } from './real-support.mjs';
import { Image, Machine, MachineError } from '../dist/entry.js';

const diskId = env.NESTLET_BUILD_DISK_ID ?? '';
const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

await test(
  'builds images in an isolated VM: steps, ignore rules, cache, failures, no network, cancel',
  { skip: skip || (diskId ? false : 'NESTLET_BUILD_DISK_ID is not set') },
  async () => {
    const context = mkdtempSync(join(tmpdir(), 'nestlet-build-ctx-'));
    // Unique per run: the build cache outlives the host, and a repeated input would be a hit.
    const nonce = `${Date.now()}`;
    writeFileSync(join(context, 'hello.txt'), `hello ${nonce}\n`);
    writeFileSync(join(context, 'secret.txt'), 'do-not-ship\n');
    writeFileSync(join(context, '.dockerignore'), 'secret.txt\n');
    const host = await startHost(2, {
      registries: [
        { name: 'docker.io', endpoint: 'registry-1.docker.io', token_hosts: ['auth.docker.io'] },
      ],
      build: { disk_id: diskId, memory_mib: 2048 },
    });
    process.env.NESTLET_SOCKET = host.socket;
    try {
      const base = await Image.pull('docker.io/library/busybox:1.37', { platform: 'linux/amd64' });
      const plan = () =>
        Image.from(base)
          .run('echo built > /built.txt')
          .env({ GREETING: 'hi' })
          .workdir('/app')
          .copy('hello.txt', '/app/hello.txt');
      const first = await plan().build('app:1', { context });
      assert.match(first.digest, /^sha256:[0-9a-f]{64}$/);
      assert.equal(first.network, 'none');
      assert.ok(first.totalSteps >= 3);
      // The image boots and holds what the steps made, but not the ignored file.
      const machine = await Machine.builder().image(first).cpus(1).memoryMiB(512).start();
      const shown = await machine.exec(['/bin/cat', '/built.txt', '/app/hello.txt']);
      assert.equal(text(shown.stdout), `built\nhello ${nonce}`);
      assert.notEqual((await machine.exec(['/bin/ls', '/app/secret.txt'])).exitCode, 0);
      await machine.destroy();
      // The base is unchanged and the tag resolves to the digest.
      assert.equal((await Image.inspect('app:1')).image.digest, first.digest);
      // Same inputs reuse every step; a changed file rebuilds the copy and what follows.
      const again = await plan().build('app:1', { context });
      assert.equal(again.cachedSteps, again.totalSteps);
      writeFileSync(join(context, 'hello.txt'), `changed ${nonce}\n`);
      const changed = await plan().build('app:1', { context });
      assert.ok(changed.cachedSteps < changed.totalSteps);
      assert.ok(changed.cachedSteps > 0);
      const uncached = await plan().build('app:1', { context, cache: false });
      assert.equal(uncached.cachedSteps, 0);
      // A failing step names itself and its status, and tags nothing.
      await assert.rejects(Image.from(base).run('exit 3').build('bad:1', { context }), (error) => {
        assert.equal(error.kind, 'build-failed');
        assert.ok(error instanceof MachineError);
        assert.match(error.detail ?? '', /exit code: 3/);
        return true;
      });
      await assert.rejects(Image.inspect('bad:1'), { kind: 'not-found' });
      // Builds are offline by default.
      await assert.rejects(
        Image.from(base).run('wget -T 3 -q -O- http://1.1.1.1/').build('net:1', { context }),
        { kind: 'build-failed' },
      );
      // Unsupported instructions are rejected naming the line.
      const dockerfile = join(context, 'Dockerfile');
      writeFileSync(dockerfile, 'FROM busybox\nADD x /y\n');
      await assert.rejects(Image.dockerfile(dockerfile).build('add:1'), (error) => {
        assert.equal(error.kind, 'invalid-argument');
        assert.ok(error instanceof MachineError);
        assert.match(error.detail ?? '', /line 2/);
        return true;
      });
      // Cancelling stops the build VM.
      const controller = new AbortController();
      const slow = Image.from(base).run('sleep 120').build('slow:1', {
        context,
        signal: controller.signal,
      });
      await new Promise((resolve) => setTimeout(resolve, 15000));
      assert.equal(qemus(), 1);
      controller.abort();
      await assert.rejects(slow);
      for (let tries = 0; tries < 50 && qemus() > 0; tries++)
        await new Promise((resolve) => setTimeout(resolve, 200));
      assert.equal(qemus(), 0, 'the build VM is gone');
    } finally {
      delete process.env.NESTLET_SOCKET;
      await host.close();
      rmSync(context, { recursive: true, force: true });
    }
    assert.equal(qemus(), 0, 'no QEMU process is left');
  },
);
