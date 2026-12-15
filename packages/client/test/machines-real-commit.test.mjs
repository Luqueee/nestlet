// Committing a running image machine on a real host: the changes become one layer in the
// isolated build VM and a machine booted from the result has them. Opt in like
// machines-real-build.test.mjs (NESTLET_BUILD_DISK_ID must name a disk built by
// build-builder.sh from the current scripts) with boot assets whose agent knows `agent sync`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { startHost, skip, env, qemus } from './real-support.mjs';
import { Image, Machine, MachineConfigError, MachineError } from '../dist/entry.js';

const diskId = env.NESTLET_BUILD_DISK_ID ?? '';
const text = (/** @type {Uint8Array} */ bytes) => new TextDecoder().decode(bytes).trim();

/** @param {import('../dist/entry.js').Machine} machine @param {string} script */
async function sh(machine, script) {
  const result = await machine.exec(['/bin/sh', '-c', script]);
  assert.equal(result.exitCode, 0, text(result.stderr));
  return text(result.stdout);
}

await test(
  'commits a running image machine as one layer without disturbing it',
  { skip: skip || (diskId ? false : 'NESTLET_BUILD_DISK_ID is not set') },
  async () => {
    const host = await startHost(3, {
      registries: [
        { name: 'docker.io', endpoint: 'registry-1.docker.io', token_hosts: ['auth.docker.io'] },
      ],
      build: { disk_id: diskId, memory_mib: 2048 },
    });
    process.env.NESTLET_SOCKET = host.socket;
    try {
      const base = await Image.pull('docker.io/library/busybox:1.37', { platform: 'linux/amd64' });
      const source = await Machine.builder().image(base).cpus(1).memoryMiB(512).start();
      // An untouched machine commits an empty layer: nothing the runtime made is carried.
      const untouched = await source.commit('untouched:1');
      const layers = (await Image.inspect(untouched)).layers;
      assert.equal(layers.length, 2);
      assert.ok(
        Number(layers[1]?.sizeBytes) <= 10240,
        `an empty layer, not ${layers[1]?.sizeBytes}`,
      );

      await sh(
        source,
        'echo changed > /etc/hostname; echo new > /added.txt; mkdir /dir; echo deep > /dir/f; ' +
          'ln -s /added.txt /link; rm /bin/wget; chmod 700 /bin/cat; echo big > /big; ' +
          'dd if=/dev/zero of=/big bs=1M count=3 2>/dev/null',
      );
      const image = await source.commit('changed:1');
      assert.match(image.digest, /^sha256:[0-9a-f]{64}$/);
      assert.notEqual(image.digest, base.digest);

      // The source keeps running with its state, and what it does next is not committed.
      assert.equal(await sh(source, 'cat /added.txt; echo later > /later.txt'), 'new');
      assert.equal(source.state, 'running');

      const copy = await Machine.builder().image('changed:1').cpus(1).memoryMiB(512).start();
      assert.equal(
        await sh(copy, 'cat /etc/hostname /added.txt /dir/f; readlink /link'),
        'changed\nnew\ndeep\nadded.txt',
      );
      assert.equal(
        await sh(copy, 'ls /bin/wget 2>&1 || echo gone'),
        'ls: /bin/wget: No such file or directory\ngone',
      );
      assert.equal(await sh(copy, 'stat -c %a /bin/cat; stat -c %s /big'), '700\n3145728');
      assert.equal(
        await sh(copy, 'ls /later.txt 2>&1 || echo absent'),
        'ls: /later.txt: No such file or directory\nabsent',
      );
      // Unchanged files are shared with the base, which is untouched.
      const original = await Machine.builder().image(base).cpus(1).memoryMiB(512).start();
      assert.equal(
        await sh(original, 'ls /added.txt 2>&1 || echo absent; ls /bin/wget'),
        'ls: /added.txt: No such file or directory\nabsent\n/bin/wget',
      );
      const detail = await Image.inspect(image);
      assert.equal(detail.layers.length, 2);

      // Failures leave the machine usable and nothing tagged.
      await assert.rejects(source.commit(''), MachineConfigError);
      await assert.rejects(source.commit('Not A Tag!'), { kind: 'invalid-argument' });
      assert.equal(await sh(source, 'echo alive'), 'alive');
      await copy.destroy();
      await original.destroy();
      await source.destroy();
      await assert.rejects(source.commit('late:1'), MachineError);
      await assert.rejects(Image.inspect('late:1'), { kind: 'not-found' });
    } finally {
      delete process.env.NESTLET_SOCKET;
      await host.close();
    }
    assert.equal(qemus(), 0, 'no QEMU process is left');
  },
);
