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
