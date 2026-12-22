'use strict';

const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { readFile } = require('node:fs/promises');
const { test } = require('node:test');

const addon = require(process.env.NESTLET_NODE_ADDON!);
const path = process.env.NESTLET_TEST_ENGINE_DIR!;

test('protobuf calls preserve terminal status and cancel waiting reads without blocking Node', async () => {
  const manifest = await readFile(`${path}/MANIFEST.json`);
  const runtime = await addon.open({
    path,
    version: JSON.parse(manifest).version,
    manifestSha256: createHash('sha256').update(manifest).digest(),
    engineLimit: 1n << 32n,
    storageLimit: 1n << 30n,
  });
  try {
    const unary = await runtime.start('NegotiateCapabilities', 'unary');
    const sent = unary.send(Buffer.alloc(0));
    const finished = unary.finish();
    await Promise.all([sent, finished]);
    const answer = await unary.receive();
    assert.ok(Buffer.isBuffer(answer.message));
    const terminal = await unary.receive();
    assert.equal(terminal.status.code, 0);
    assert.ok(Buffer.isBuffer(terminal.status.message));
    assert.ok(Buffer.isBuffer(terminal.status.details));

    const pending = await runtime.start('RunMachineProcess', 'bidi');
    const reads = [pending.receive(), pending.receive(), pending.receive()];
    let timerFired = false;
    await new Promise(resolve => setTimeout(() => { timerFired = true; resolve(); }, 20));
    assert.equal(timerFired, true);
    await pending.cancel();
    for (const result of await Promise.all(reads)) assert.equal(result.status.code, 1);

    const unknown = await runtime.start('NotAMethod', 'unary');
    await unknown.send(Buffer.alloc(0));
    await unknown.finish();
    assert.equal((await unknown.receive()).status.code, 12);

    const missing = await runtime.start('GetMachine', 'unary');
    const id = Buffer.from('00000000-0000-4000-8000-000000000000');
    const input = Buffer.concat([Buffer.from([0x0a, id.length]), id]);
    const write = missing.send(input);
    input.fill(0);
    await write;
    await missing.finish();
    assert.equal((await missing.receive()).status.code, 5);
  } finally {
    await runtime.close();
  }
});
