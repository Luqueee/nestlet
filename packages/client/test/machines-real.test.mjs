// Boots machines from a sealed system disk on a real host: start, seal, fork, volumes.
// Opt in with NESTLET_SYSTEM_DISK_STORE and NESTLET_SYSTEM_DISK_ID; the host needs the rest.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNestletClient, Network } from '../dist/index.js';
import { hostKey, identity, need, qemus, run, skip } from './real-support.mjs';

await test('starts, runs a command, seals and destroys a machine', { skip }, async () => {
  const client = createNestletClient({
    host: {
      executable: need('NESTLET_HOST_BIN'),
      assets: {
        kernel: need('NESTLET_KERNEL'),
        initramfs: need('NESTLET_INITRAMFS'),
        bootImage: need('NESTLET_BOOT_IMAGE'),
        blankDisk: need('NESTLET_BLANK_DISK'),
        cacheDir: need('NESTLET_CACHE_DIR'),
      },
      backend: { kind: 'qemu' },
      images: { image: need('NESTLET_IMAGE_DIR') },
      system: {
        store: need('NESTLET_SYSTEM_DISK_STORE'),
        firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
        maxMachines: 1,
      },
    },
  });
  try {
    assert.equal((await client.machines.negotiate()).systemDisks, true);
    const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
    await using machine = await client.machines
      .builder()
      .system(disk)
      .cpus(2)
      .memoryMiB(1024)
      .start();
    const result = await machine.exec('echo nestlet');
    assert.equal(result.exitCode, 0);
    assert.equal(new TextDecoder().decode(result.stdout).trim(), 'nestlet');
    const generation = `sdk-test-${Date.now()}`;
    const sealed = await machine.seal(generation);
    assert.equal(sealed.id, generation);
    assert.equal(sealed.parentId, disk.id);
  } finally {
    await client.close();
  }
});

await test('forks a running machine: files survive, processes do not', { skip }, async () => {
  const client = createNestletClient({
    host: {
      executable: need('NESTLET_HOST_BIN'),
      assets: {
        kernel: need('NESTLET_KERNEL'),
        initramfs: need('NESTLET_INITRAMFS'),
        bootImage: need('NESTLET_BOOT_IMAGE'),
        blankDisk: need('NESTLET_BLANK_DISK'),
        cacheDir: need('NESTLET_CACHE_DIR'),
      },
      backend: { kind: 'qemu' },
      images: { image: need('NESTLET_IMAGE_DIR') },
      system: {
        store: need('NESTLET_SYSTEM_DISK_STORE'),
        firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
        maxMachines: 2,
      },
    },
  });
  try {
    assert.equal((await client.machines.negotiate()).liveDiskCapture, true);
    const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
    await using source = await client.machines
      .builder()
      .system(disk)
      .cpus(2)
      .memoryMiB(1024)
      .start();
    await run(source, 'echo kept > /var/tmp/fork-marker && sync');
    await run(source, 'setsid sleep 3600 </dev/null >/dev/null 2>&1 &');
    await using child = await source.fork({ name: 'child' });
    assert.notEqual(child.id, source.id);
    assert.equal(child.name, 'child');
    assert.equal(await run(child, 'cat /var/tmp/fork-marker'), 'kept');
    assert.equal(await run(child, 'pgrep -c -x sleep || true'), '0');
    assert.equal(await run(source, 'pgrep -c -x sleep'), '1');
    assert.notEqual(
      await run(child, 'cat /proc/sys/kernel/random/boot_id'),
      await run(source, 'cat /proc/sys/kernel/random/boot_id'),
    );
    // Fresh identities: neither the machine ID nor the SSH host keys are the source's.
    for (const read of [identity, hostKey]) {
      const [fromSource, fromChild] = [await read(source), await read(child)];
      assert.ok(fromSource && fromChild, String(read));
      assert.notEqual(fromChild, fromSource, String(read));
    }
  } finally {
    await client.close();
  }
});

await test(
  'forks three children concurrently: independent disks and identities, parent may go away',
  { skip },
  async () => {
    const client = createNestletClient({
      host: {
        executable: need('NESTLET_HOST_BIN'),
        assets: {
          kernel: need('NESTLET_KERNEL'),
          initramfs: need('NESTLET_INITRAMFS'),
          bootImage: need('NESTLET_BOOT_IMAGE'),
          blankDisk: need('NESTLET_BLANK_DISK'),
          cacheDir: need('NESTLET_CACHE_DIR'),
        },
        backend: { kind: 'qemu' },
        images: { image: need('NESTLET_IMAGE_DIR') },
        system: {
          store: need('NESTLET_SYSTEM_DISK_STORE'),
          firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
          maxMachines: 4,
        },
      },
    });
    try {
      const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const source = await client.machines.builder().system(disk).cpus(2).memoryMiB(1024).start();
      await run(source, 'echo before > /root/marker && sync');
      await run(source, 'setsid sleep 3605 </dev/null >/dev/null 2>&1 &');
      const children = await Promise.all([
        source.fork({ name: 'fork-a' }),
        source.fork({ name: 'fork-b', cpus: 1, memoryMiB: 512 }),
        source.fork(),
      ]);
      assert.equal(await run(children[1], 'nproc'), '1');
      // Disk state is inherited; processes are not.
      for (const child of children) {
        assert.equal(await run(child, 'cat /root/marker'), 'before');
        assert.equal(await run(child, "pgrep -f '[s]leep 3605' || echo none"), 'none');
      }
      // Writes diverge in every direction.
      await Promise.all(
        children.map((child, i) => run(child, `echo child-${i} > /root/marker && sync`)),
      );
      await run(source, 'echo source > /root/marker && sync');
      for (const [i, child] of children.entries()) {
        assert.equal(await run(child, 'cat /root/marker'), `child-${i}`);
      }
      assert.equal(await run(source, 'cat /root/marker'), 'source');
      // Each machine has its own machine-id and SSH host key.
      const ids = await Promise.all([source, ...children].map(identity));
      assert.equal(new Set(ids).size, 4, `identities collide: ${ids.join(' | ')}`);
      // A taken name is refused and nothing stays reserved; the host is at its limit.
      await assert.rejects(source.fork({ name: 'fork-a' }), { kind: 'already-exists' });
      await assert.rejects(source.fork(), { kind: 'resource-exhausted' });
      await children[2].destroy();
      const replacement = await source.fork({ name: 'fork-c' });
      assert.equal(await run(replacement, 'cat /root/marker'), 'source');
      // Children keep working after the parent is destroyed.
      await source.destroy();
      assert.equal(await run(children[0], 'cat /root/marker'), 'child-0');
      assert.equal(await run(replacement, 'cat /root/marker'), 'source');
    } finally {
      await client.close();
    }
  },
);

await test(
  'a fork whose second boot fails leaves nothing behind and the source untouched',
  { skip },
  async () => {
    const client = createNestletClient({
      host: {
        executable: need('NESTLET_HOST_BIN'),
        assets: {
          kernel: need('NESTLET_KERNEL'),
          initramfs: need('NESTLET_INITRAMFS'),
          bootImage: need('NESTLET_BOOT_IMAGE'),
          blankDisk: need('NESTLET_BLANK_DISK'),
          cacheDir: need('NESTLET_CACHE_DIR'),
        },
        backend: { kind: 'qemu' },
        images: { image: need('NESTLET_IMAGE_DIR') },
        // The bridge is approved but does not exist: the first, network-less boot of a fork
        // and its identity reset succeed, and the second boot cannot attach.
        system: {
          store: need('NESTLET_SYSTEM_DISK_STORE'),
          firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
          bridges: ['nst-missing0'],
          maxMachines: 3,
        },
      },
    });
    try {
      const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const source = await client.machines.builder().system(disk).cpus(2).memoryMiB(1024).start();
      await run(source, 'echo kept > /root/marker && sync');
      const running = qemus();
      await assert.rejects(
        source.fork({ name: 'doomed', network: Network.bridge('nst-missing0').dhcp() }),
        { kind: 'internal' },
      );
      assert.equal(qemus(), running, 'a QEMU process outlived the failed fork');
      // The source still works, and neither the name nor a place under the limit stayed reserved.
      assert.equal(await run(source, 'cat /root/marker'), 'kept');
      const named = await source.fork({ name: 'doomed' });
      const other = await source.fork();
      assert.equal(await run(named, 'cat /root/marker'), 'kept');
      assert.equal(await run(other, 'cat /root/marker'), 'kept');
      await assert.rejects(source.fork(), { kind: 'resource-exhausted' });
    } finally {
      await client.close();
    }
    assert.equal(qemus(), 0, 'machines outlived the client');
  },
);

await test(
  'a volume survives its machine and is owned by one running machine',
  { skip },
  async () => {
    const client = createNestletClient({
      host: {
        executable: need('NESTLET_HOST_BIN'),
        assets: {
          kernel: need('NESTLET_KERNEL'),
          initramfs: need('NESTLET_INITRAMFS'),
          bootImage: need('NESTLET_BOOT_IMAGE'),
          blankDisk: need('NESTLET_BLANK_DISK'),
          cacheDir: need('NESTLET_CACHE_DIR'),
        },
        backend: { kind: 'qemu' },
        images: { image: need('NESTLET_IMAGE_DIR') },
        system: {
          store: need('NESTLET_SYSTEM_DISK_STORE'),
          firmware: { code: need('NESTLET_OVMF_CODE'), varsTemplate: need('NESTLET_OVMF_VARS') },
          maxMachines: 4,
        },
      },
    });
    try {
      const { machines } = client;
      assert.equal((await machines.negotiate()).volumes, true);
      const disk = await machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      const volume = await machines.createVolume(`sdk-volume-${Date.now()}`, 64 * 1024 * 1024);
      const boot = () =>
        machines.builder().system(disk).cpus(2).memoryMiB(1024).mount(volume, '/data').start();
      const a = await boot();
      await run(a, 'echo kept > /data/marker && sync');
      await assert.rejects(boot(), { kind: 'volume-in-use' });
      assert.equal(a.state, 'running');
      await assert.rejects(machines.removeVolume(volume), { kind: 'volume-in-use' });
      await a.stop();
      const b = await boot();
      assert.deepEqual(b.mounts, [{ volume: volume.name, path: '/data' }]);
      assert.equal(await run(b, 'cat /data/marker'), 'kept');
      await assert.rejects(b.snapshot(`sdk-volume-snapshot-${Date.now()}`), {
        kind: 'unsupported-with-volumes',
      });
      await assert.rejects(b.fork(), { kind: 'unsupported-with-volumes' });
      assert.equal(b.state, 'running');
      await b.destroy();
      await machines.removeVolume(volume);
      await assert.rejects(machines.openVolume(volume.name), { kind: 'not-found' });
    } finally {
      await client.close();
    }
  },
);
