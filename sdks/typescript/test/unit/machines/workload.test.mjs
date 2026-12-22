import test from 'node:test';
import assert from 'node:assert/strict';
import { machineClient as builtMachineClient } from '../../../dist/machine/index.js';
import { HostRpcError } from '../../../dist/rpc/connection.js';
import { MachineConfigError } from '../../../dist/machine/index.js';
import { MachineState, OwnershipMode, WorkloadState } from '../../../dist/generated/machines_pb.js';

const machineClient = /** @type {typeof import('../../../src/machine/index.js').machineClient} */ (
  builtMachineClient
);

await test('lease machines skip ownership streams and replay a workload with the same request id', async () => {
  /** @type {{method: string, request: {requestId?: string, machineId?: string, image?: {reference: string}}}[]} */
  const requests = [];
  let starts = 0;
  let streams = 0;
  const running = { machineId: 'm', state: MachineState.RUNNING, mounts: [] };
  const status = { state: WorkloadState.RUNNING };
  const api = {
    /** @param {{name: string}} method @param {{requestId?: string, machineId?: string, image?: {reference: string}}} request */
    async call(method, request) {
      requests.push({ method: method.name, request });
      switch (method.name) {
        case 'CreateMachine':
          return running;
        case 'ListMachines':
          return { machines: [running], nextPageToken: '' };
        case 'StartMachineWorkload':
          if (++starts === 1) throw new HostRpcError(14);
          return { ...running, workload: status };
        case 'GetMachine':
          return { ...running, workload: status };
        case 'RenewMachineLease':
          return { ...running, leaseRemainingMs: 2000 };
        case 'DeleteMachine':
          return { ...running, state: MachineState.DESTROYED };
        default:
          throw new Error(`unexpected RPC ${method.name}`);
      }
    },
    duplex() {
      streams++;
      throw new Error('lease must not open an owner stream');
    },
  };
  const host = { machines: api };
  const owner = machineClient(async () => host, new AbortController().signal);
  try {
    const input = { image: { reference: 'http' }, lease: true };
    const machine = await owner.client.createMachine(input);
    const started = await machine.startWorkload({ imageDefault: true });
    assert.equal(started.state, 'running');
    assert.equal((await machine.workload()).state, 'running');
    assert.equal(await machine.renewLease(), 2000);
    assert.equal((await owner.client.listMachines())[0].id, 'm');
    const retries = requests.filter((r) => r.method === 'StartMachineWorkload');
    assert.equal(retries.length, 2);
    assert.equal(retries[0].request.requestId, retries[1].request.requestId);
    const requestId = retries[0].request.requestId;
    assert.ok(typeof requestId === 'string');
    assert.match(requestId, /^[0-9a-f-]{36}$/);
    assert.equal(retries[0].request.machineId, 'm');
    assert.equal(requests[0].request.image?.reference, 'http');
    assert.equal(input.requestId, undefined);
    assert.equal(streams, 0);
  } finally {
    await owner.close();
  }
});

await test('a detached machine sends its mode, opens no owner stream and survives closing the client', async () => {
  /** @type {{method: string, request: {ownershipMode?: number}}[]} */
  const requests = [];
  let streams = 0;
  const running = { machineId: 'm', state: MachineState.RUNNING, mounts: [] };
  const host = {
    machines: {
      /** @param {{name: string}} method @param {{ownershipMode?: number}} request */
      async call(method, request) {
        requests.push({ method: method.name, request });
        if (method.name === 'CreateMachine') return running;
        if (method.name === 'DeleteMachine') return { ...running, state: MachineState.DESTROYED };
        throw new Error(`unexpected RPC ${method.name}`);
      },
      duplex() {
        streams++;
        throw new Error('a detached machine must not open an owner stream');
      },
    },
  };
  const owner = machineClient(async () => host, new AbortController().signal);
  const machine = await owner.client.createMachine({
    image: { reference: 'http' },
    detached: true,
  });
  assert.equal(requests[0].request.ownershipMode, OwnershipMode.DETACHED);
  machine.abandon();
  await owner.close();
  assert.equal(streams, 0);
  assert.deepEqual(
    requests.map((r) => r.method),
    ['CreateMachine'],
    'closing the client must not delete it',
  );
  await machine.destroy();
  assert.equal(requests.at(-1)?.method, 'DeleteMachine');
  await assert.rejects(
    owner.client.createMachine({ image: { reference: 'http' }, detached: true, lease: true }),
    MachineConfigError,
  );
});
