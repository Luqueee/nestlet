// Machine workload operations use the public SDK, like the other conformance operations.

/** @typedef {import('../../dist/index.js').NestletClient} NestletClient */
/** @typedef {any} Args */
/** @typedef {(args: Args, handle?: any) => Promise<unknown> | unknown} Operation */

/** @param {NestletClient} client @param {Args} args */
export function created(client, { name, system, image, cpus, memoryMiB, lease, configuredImage }) {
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
    configuredImageId: configuredImage,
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
