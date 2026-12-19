// Machine workload operations use the public SDK, like the other conformance operations.

import { Code, ConnectError } from '@connectrpc/connect';
import { createMachineGrpcClient, OwnershipMode } from '../../dist/grpc.js';

/** @typedef {import('../../dist/index.js').NestletClient} NestletClient */
/** @typedef {any} Args */
/** @typedef {(args: Args, handle?: any) => Promise<unknown> | unknown} Operation */

/** @param {NestletClient} client @param {Args} args */
export function created(client, { name, system, image, cpus, memoryMiB, lease, detached }) {
  const diskId = typeof system === 'string' ? system : system?.id;
  const reference =
    typeof image === 'string'
      ? { reference: image }
      : image && { hostId: image.hostId, reference: image.digest };
  const options = {
    name,
    diskId,
    image: reference,
    cpus,
    memoryMib: memoryMiB,
    lease,
    detached,
  };
  return client.machines.createMachine(
    Object.fromEntries(Object.entries(options).filter(([, value]) => value !== undefined)),
  );
}

/** @param {NestletClient} client @param {Args} args */
async function listMachines(client, { id }) {
  const list = await client.machines.listMachines();
  return {
    total: list.length,
    ordered: list.every(
      (machine, index) => index === 0 || /** @type {any} */ (list[index - 1]).id < machine.id,
    ),
    entry: list.find((machine) => machine.id === id) ?? null,
  };
}

/** @param {NestletClient} client @returns {Record<string, Operation>} */
export function workloadOperations(client) {
  return {
    'machines.renewLease': async ({ id }, handle) => ({
      leaseRemainingMs: await (handle
        ? handle.renewLease()
        : client.machines.renewMachineLease(id)),
    }),
    // What the SDK leaves to the generated client: the code the host answers an owner stream with ...
    'machines.own': async ({ id }) => {
      const stream = createMachineGrpcClient(process.env.NESTLET_SOCKET ?? '').ownMachine({
        machineId: id,
      });
      try {
        for await (const _ of stream) break;
        return { code: 'OK' };
      } catch (error) {
        return { code: Code[ConnectError.from(error).code] };
      }
    },
    // ... and the ownership mode it reports.
    'machines.ownership': async ({ id }) => {
      const reply = await createMachineGrpcClient(process.env.NESTLET_SOCKET ?? '').getMachine({
        machineId: id,
      });
      return { ownershipMode: `OWNERSHIP_MODE_${OwnershipMode[reply.ownershipMode]}` };
    },
    'machines.list': (args) => listMachines(client, args),
    'machines.startWorkload': ({ command, requestId }, handle) =>
      handle.startWorkload({
        ...(command === undefined ? { imageDefault: true } : { argv: command }),
        ...(requestId === undefined ? {} : { requestId }),
      }),
    'machines.workload': async (_args, handle) => {
      const status = await handle.workload();
      return (
        status && {
          state: `WORKLOAD_STATE_${status.state.toUpperCase()}`,
          ...(status.exit?.code === undefined ? {} : { exitCode: status.exit.code }),
        }
      );
    },
  };
}
