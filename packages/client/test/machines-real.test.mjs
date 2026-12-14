// Boots one machine from a sealed system disk on a real host and seals a generation from it.
// Opt in with NESTLET_SYSTEM_DISK_STORE and NESTLET_SYSTEM_DISK_ID; the host needs the rest.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createNestletClient } from '../dist/index.js';

const env = process.env;
const skip =
  env.NESTLET_SYSTEM_DISK_STORE && env.NESTLET_SYSTEM_DISK_ID
    ? false
    : 'NESTLET_SYSTEM_DISK_STORE and NESTLET_SYSTEM_DISK_ID are not set';

/** @param {string} name */
function need(name) {
  const value = env[name];
  if (!value) throw new Error(`${name} must be set`);
  return value;
}

/** @param {import('../dist/index.js').Machine} machine @param {string} command */
const run = async (machine, command) => {
  const result = await machine.exec(command);
  assert.equal(result.exitCode, 0);
  return new TextDecoder().decode(result.stdout).trim();
};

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
    await run(source, 'nohup sleep 3600 >/dev/null 2>&1 & echo started');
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
    for (const identity of ['cat /etc/machine-id', 'cat /etc/ssh/ssh_host_ed25519_key.pub']) {
      const [fromSource, fromChild] = [await run(source, identity), await run(child, identity)];
      assert.ok(fromSource && fromChild, identity);
      assert.notEqual(fromChild, fromSource, identity);
    }
  } finally {
    await client.close();
  }
});

await test(
  'restores a snapshot: memory and processes survive, restores are independent',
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
          maxMachines: 3,
        },
      },
    });
    try {
      assert.equal((await client.machines.negotiate()).memoryCheckpoint, true);
      const disk = await client.machines.openDisk(need('NESTLET_SYSTEM_DISK_ID'));
      await using source = await client.machines
        .builder()
        .system(disk)
        .cpus(2)
        .memoryMiB(1024)
        .start();
      await run(source, 'echo before > /dev/shm/value && sync');
      const pid = await run(source, 'nohup sleep 3600 >/dev/null 2>&1 & echo $!');
      const bootId = await run(source, 'cat /proc/sys/kernel/random/boot_id');
      const snapshot = await source.snapshot(`sdk-snapshot-${Date.now()}`);
      assert.equal(snapshot.containsMemory, true);
      await run(source, 'echo after > /dev/shm/value');
      await using first = await client.machines.restore(snapshot);
      await using second = await client.machines.restore(snapshot);
      assert.equal(typeof first.restored?.clockRefreshed, 'boolean');
      for (const machine of [first, second]) {
        assert.equal(await run(machine, 'cat /dev/shm/value'), 'before');
        assert.equal(await run(machine, `test -d /proc/${pid} && echo alive`), 'alive');
        assert.equal(await run(machine, 'cat /proc/sys/kernel/random/boot_id'), bootId);
      }
      await run(first, 'echo first > /dev/shm/value');
      assert.equal(await run(second, 'cat /dev/shm/value'), 'before');
      assert.equal(await run(source, 'cat /dev/shm/value'), 'after');
      await client.machines.removeSnapshot(snapshot);
      assert.equal(first.state, 'running');
    } finally {
      await client.close();
    }
  },
);
