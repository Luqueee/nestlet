// Reclaim time of a machine whose owner process is killed, on a real host: the owner stream
// ends with the process, and the host destroys the machine and its QEMU within the bound it
// advertises in `negotiate().machineLeaseMs`, plus the time QEMU takes to exit.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Client, credentials } from '@grpc/grpc-js';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { MachineState } from '../../dist/generated/machines_pb.js';
import { methods, typeName } from '../support/methods.mjs';

const test = t.test(nodeTest);
// What QEMU may take to exit once the host has decided, beyond the advertised bound.
const marginMs = 5000;

/**
 * The owner: opens a machine on the host, prints its id and idles until it is killed.
 * It uses the public client, so its owner stream is the SDK's own.
 */
const ownerScript = `
import { createNestletClient } from ${JSON.stringify(new URL('../../dist/index.js', import.meta.url).href)};
const client = createNestletClient({ socketPath: process.env.NESTLET_TEST_SOCKET });
const disk = await client.machines.openDisk(process.env.NESTLET_TEST_DISK);
const machine = await client.machines.builder().system(disk).start();
console.log(machine.id);
setInterval(() => {}, 1 << 30);
`;

/**
 * One unary call with the raw wire client: a call through the SDK's machine handle would make
 * this process the owner too.
 * @template {import('@bufbuild/protobuf').DescMessage} I
 * @template {import('@bufbuild/protobuf').DescMessage} O
 * @param {Client} client
 * @param {import('@bufbuild/protobuf').DescMethodUnary<I, O>} method
 * @param {import('@bufbuild/protobuf').MessageInitShape<I>} request
 * @returns {Promise<import('@bufbuild/protobuf').MessageShape<O>>}
 */
const unary = (client, method, request) =>
  new Promise((resolve, reject) =>
    client.makeUnaryRequest(
      `/${typeName}/${method.name}`,
      (/** @type {import('@bufbuild/protobuf').MessageInitShape<I>} */ value) =>
        Buffer.from(toBinary(method.input, create(method.input, value))),
      (/** @type {Buffer} */ bytes) => fromBinary(method.output, bytes),
      request,
      { deadline: Date.now() + 10_000 },
      (error, reply) => (error || !reply ? reject(error) : resolve(reply)),
    ),
  );

/**
 * @param {import('node:stream').Readable | null} stream
 * @returns {Promise<string>}
 */
const firstLine = (stream) =>
  new Promise((resolve, reject) => {
    if (!stream) return reject(new Error('the owner has no output'));
    let text = '';
    const timer = setTimeout(() => reject(new Error('the owner did not start a machine')), 90_000);
    stream.on('data', (/** @type {Buffer} */ chunk) => {
      text += chunk.toString();
      const end = text.indexOf('\n');
      if (end >= 0) {
        clearTimeout(timer);
        resolve(text.slice(0, end).trim());
      }
    });
    stream.on('end', () => reject(new Error('the owner exited before it started a machine')));
  });

test(
  'a machine is reclaimed within the advertised bound after its owner process is killed',
  { timeout: 180_000, needs: ['qemus', 'host'] },
  async ({ host, qemus }) => {
    const api = new Client(`unix:${host.socket}`, credentials.createInsecure());
    /** @type {import('node:child_process').ChildProcess | undefined} */
    let owner;
    try {
      const { machineLeaseMs } = await unary(api, methods.negotiate, {});
      assert.ok(machineLeaseMs > 0, 'the host advertises its bound');
      owner = spawn(process.execPath, ['--input-type=module', '-e', ownerScript], {
        env: {
          ...process.env,
          NESTLET_TEST_SOCKET: host.socket,
          NESTLET_TEST_DISK: process.env.NESTLET_SYSTEM_DISK_ID ?? '',
        },
        stdio: ['ignore', 'pipe', 'inherit'],
      });
      const id = await firstLine(owner.stdout);
      const state = async () => (await unary(api, methods.inspect, { machineId: id })).state;
      assert.equal(await state(), MachineState.RUNNING);
      assert.ok(qemus.count() >= 1, 'the machine has its QEMU');
      // Long enough for the machine to be reclaimed if its stream did not hold it.
      await sleep(machineLeaseMs + 1000);
      assert.equal(await state(), MachineState.RUNNING, 'an open owner stream keeps the machine');

      const killedAt = performance.now();
      owner.kill('SIGKILL');
      /** @type {number | undefined} */
      let destroyedAt;
      /** @type {number | undefined} */
      let goneAt;
      // The host marks the machine destroyed just after QEMU exits: wait for both.
      while (goneAt === undefined || destroyedAt === undefined) {
        const elapsed = performance.now() - killedAt;
        assert.ok(elapsed < machineLeaseMs + marginMs, `not reclaimed after ${elapsed} ms`);
        if (destroyedAt === undefined && (await state()) === MachineState.DESTROYED)
          destroyedAt = performance.now() - killedAt;
        if (goneAt === undefined && qemus.count() === 0) goneAt = performance.now() - killedAt;
        await sleep(25);
      }
      console.log(
        `owner killed: machine destroyed after ${Math.round(destroyedAt)} ms, QEMU gone after ${Math.round(goneAt)} ms, advertised bound ${machineLeaseMs} ms`,
      );
      assert.ok(goneAt <= machineLeaseMs + marginMs);
    } finally {
      owner?.kill('SIGKILL');
      api.close();
    }
  },
);
