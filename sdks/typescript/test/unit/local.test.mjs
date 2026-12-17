import test from 'node:test';
import assert from 'node:assert/strict';
import { chmod, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Image, Machine, Snapshot } from '../../dist/index.js';
import { archive } from '../support/images-catalog.mjs';

/** @param {(context: { dir: string, log: string }) => Promise<void>} body */
async function environment(body) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-local-test-'));
  const log = join(dir, 'events');
  const helper = fileURLToPath(new URL('../support/managed-host.mjs', import.meta.url));
  const executable = join(dir, 'nestlet-host');
  await writeFile(
    executable,
    `#!/bin/sh\nexec ${JSON.stringify(process.execPath)} ${JSON.stringify(helper)} "$@"\n`,
  );
  await chmod(executable, 0o700);
  const names = ['PATH', 'TMPDIR', 'NESTLET_SOCKET', 'NESTLET_TEST_LOG', 'NESTLET_TEST_BEHAVIOR'];
  const saved = new Map(names.map((name) => [name, process.env[name]]));
  process.env.PATH = dir;
  process.env.TMPDIR = dir;
  process.env.NESTLET_TEST_LOG = log;
  delete process.env.NESTLET_SOCKET;
  delete process.env.NESTLET_TEST_BEHAVIOR;
  try {
    await body({ dir, log });
  } finally {
    for (const [name, value] of saved) {
      if (value === undefined) delete process.env[name];
      else process.env[name] = value;
    }
    await rm(dir, { recursive: true, force: true });
  }
}

await test('local machines share a host and snapshots keep it alive', async () => {
  await environment(async ({ log }) => {
    const later = Machine.builder().system('base');
    const [first, second] = await Promise.all([Machine.start('base'), Machine.start('base')]);
    const snapshot = await first.snapshot('saved');
    await first.destroy();
    await second.destroy();
    assert.equal(await readFile(log, 'utf8'), 'start\n');
    const restored = await Machine.restore(snapshot);
    await Snapshot.remove(snapshot);
    await restored.destroy();
    assert.equal(await readFile(log, 'utf8'), 'start\nstop\n');
    const next = await later.start();
    await next.destroy();
    assert.equal(await readFile(log, 'utf8'), 'start\nstop\nstart\nstop\n');
  });
});

await test('the root API boots an image without a socket', async () => {
  await environment(async ({ log }) => {
    const machine = await Machine.start({ image: 'app:latest' });
    await machine.destroy();
    assert.equal(await readFile(log, 'utf8'), 'start\nimage:app:latest\nstop\n');
  });
});

await test('an image handle survives a managed host restart', async () => {
  await environment(async ({ dir, log }) => {
    const path = join(dir, 'image.tar');
    await writeFile(path, archive(64));
    const image = await Image.load(path, { tag: 'app:latest' });
    const machine = await Machine.start(image);
    await machine.destroy();
    assert.equal(await readFile(log, 'utf8'), `start\nstop\nstart\nimage:${image.digest}\nstop\n`);
  });
});
await test('startup failure reports the host reason and allows another attempt', async () => {
  await environment(async ({ log }) => {
    process.env.NESTLET_TEST_BEHAVIOR = 'error';
    await assert.rejects(Machine.start('base'), /profile missing/);
    delete process.env.NESTLET_TEST_BEHAVIOR;
    const machine = await Machine.start('base');
    await machine.destroy();
    assert.equal(await readFile(log, 'utf8'), 'start\nstop\n');
  });
});

await test('uncertain host shutdown retains its private directory', async () => {
  await environment(async ({ dir, log }) => {
    process.env.NESTLET_TEST_BEHAVIOR = 'uncertain';
    const machine = await Machine.start('base');
    await assert.rejects(machine.destroy(), /close failed|cleanup failed/);
    await assert.rejects(Machine.start('base'), /close failed|cleanup failed/);
    assert.equal(await readFile(log, 'utf8'), 'start\nstop\n');
    assert.ok(
      (await readdir(dir)).some((name) => name.startsWith('nestlet-') && name !== 'nestlet-host'),
    );
  });
});
