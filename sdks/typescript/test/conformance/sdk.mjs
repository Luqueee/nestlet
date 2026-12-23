// The TypeScript SDK as the scenarios see it: each operation name of the API annotations mapped to
// a call of the public SDK, and each SDK error mapped to the reason the host reported. Nothing
// here reaches below the public surface (`dist/index.js` and the `machines` entry point).
import { Image } from '../../dist/entry.js';
import { capture } from './capture.mjs';
import { created, workloadOperations } from './workload.mjs';
import {
  InvalidReferenceError,
  MachineConfigError,
  MachineError,
  Network,
  UnsupportedHostError,
} from '../../dist/index.js';

/** @typedef {import('../../dist/index.js').NestletClient} NestletClient */
/** @typedef {any} Args */
/** @typedef {(args: Args, handle?: any) => Promise<unknown> | unknown} Operation */

/** The network plan of a `start` argument: `"dhcp"` or `{ mode, bridge?, address?, gateway?, dns? }`. @param {any} network */
function networkInput(network) {
  if (network === undefined || network === 'dhcp') return network;
  if (network.mode === 'nat') return Network.nat();
  const bridge = Network.bridge(network.bridge);
  return network.mode === 'static'
    ? bridge.static({ address: network.address, gateway: network.gateway, dns: network.dns })
    : bridge.dhcp();
}

/** The builder of a `start` step; each field is applied only when the step gives it. @param {NestletClient} client @param {Args} args */
function builder(client, args) {
  let next = client.machines.builder(args.name);
  const apply = /** @type {Record<string, (value: any) => unknown>} */ ({
    system: (value) => next.system(value),
    image: (value) => next.image(value),
    snapshot: (value) => next.snapshot(value),
    cpus: (value) => next.cpus(value),
    memoryMiB: (value) => next.memoryMiB(value),
    networkTimeoutMs: (value) => next.networkTimeoutMs(value),
    network: (value) => next.network(networkInput(value)),
  });
  for (const [field, set] of Object.entries(apply))
    if (args[field] !== undefined) next = /** @type {typeof next} */ (set(args[field]));
  for (const { volume, path, ...options } of args.mounts ?? [])
    next = next.mount(volume, path, options);
  // After the network: a forward needs a NAT plan.
  if (args.forward !== undefined) next = next.forward(args.forward);
  return next;
}

/** @param {NestletClient} client @param {Args} args */
function start(client, args) {
  return args.lease || args.detached ? created(client, args) : builder(client, args).start();
}

/**
 * The `run` operation: spawns a process, feeds `input` in order (`{stdin}`, `{resize}`, `{eof}`),
 * and reads it to its end. `killAfterMs` kills it through the SDK; the result then says
 * `killed` and has no exit, and any other failure stays a failure.
 * @param {any} handle @param {Args} args
 */
async function runProcess(handle, { command, options = {}, input, killAfterMs }) {
  const process = await handle.spawn(command, { ...options, stdin: input !== undefined });
  let killed = false;
  const timer =
    killAfterMs === undefined
      ? undefined
      : setTimeout(() => {
          killed = true;
          process.kill();
        }, killAfterMs);
  const out = capture(process.stdout);
  const feed = async () => {
    for (const item of input ?? []) {
      if (item.after !== undefined) await out.waitFor(item.after);
      if ('stdin' in item) await process.stdin.write(item.stdin);
      else if ('resize' in item) await process.resize(item.resize);
      else await process.stdin.end();
    }
  };
  try {
    const [stdout, stderr, exit, fed] = await Promise.allSettled([
      out.done,
      capture(process.stderr).done,
      process.exited,
      feed(),
    ]);
    if (exit.status === 'rejected') {
      if (killed) return { killed: true };
      throw exit.reason;
    }
    for (const part of [stdout, stderr, fed]) if (part.status === 'rejected') throw part.reason;
    const { code, signal } = exit.value;
    return {
      exitCode: code,
      signal,
      stdout: /** @type {PromiseFulfilledResult<Buffer>} */ (stdout).value,
      stderr: /** @type {PromiseFulfilledResult<Buffer>} */ (stderr).value,
      killed: false,
    };
  } finally {
    clearTimeout(timer);
    await process[Symbol.asyncDispose]();
  }
}

/** The `connect` operation: one HTTP request to a loopback endpoint; refusal and silence are `connected: false`. @param {Args} args */
async function connect({ host, port, timeoutMs = 1000 }) {
  try {
    const response = await fetch(`http://${host}:${port}/`, {
      signal: AbortSignal.timeout(timeoutMs),
    });
    return { connected: true, status: response.status, body: await response.text() };
  } catch {
    return { connected: false };
  }
}

/** A machine operation that returns the machine: it reports the state the host left it in. @param {(handle: any, args: Args) => Promise<unknown>} run @returns {Operation} */
const settled = (run) => async (args, handle) => {
  await run(handle, args);
  return handle;
};

/** The build of a `buildImage` step: a plan through the machines entry point or a Dockerfile text. @param {NestletClient} client @param {Args} args */
function build(client, args) {
  const { plan, tag, dockerfile, context, ignore, network, cache, timeoutMs } = args;
  const options = Object.fromEntries(
    Object.entries({ context, ignore, network, cache, timeoutMs }).filter(
      ([, v]) => v !== undefined,
    ),
  );
  if (dockerfile !== undefined) return client.machines.buildImage({ tag, dockerfile, ...options });
  let steps = Image.from(plan.base);
  for (const step of plan.steps) {
    if ('run' in step) steps = steps.run(step.run);
    else if ('env' in step) steps = steps.env(step.env);
    else if ('workdir' in step) steps = steps.workdir(step.workdir);
    else steps = steps.copy(step.copy.source, step.copy.destination);
  }
  return steps.build(tag, options);
}

/** @param {NestletClient['machines']} machines @param {Args} args @param {any} handle */
function forkMachine(machines, { source, options }, handle) {
  const opts =
    options?.network === undefined
      ? options
      : { ...options, network: networkInput(options.network) };
  return handle ? handle.fork(opts) : machines.fork(source, opts);
}

/**
 * The operations by neutral name. `handle` is the captured machine of a step with `on`.
 * @param {NestletClient} client @returns {Record<string, Operation>}
 */
export function operations(client) {
  const machines = client.machines;
  return {
    negotiate: () => machines.negotiate(),
    openDisk: ({ id }) => machines.openDisk(id),
    'disks.import': ({ path, id, role }) => machines.importSystemDisk({ path, id, role }),
    start: (args) => start(client, args),
    inspect: settled((handle) => handle.refresh()),
    refresh: settled((handle) => handle.refresh()),
    open: ({ id }) => machines.open(id),
    abandon: settled((handle) => handle.abandon()),
    exec: ({ command, options }, handle) => handle.exec(command, options),
    run: (args, handle) => runProcess(handle, args),
    ...workloadOperations(client),
    connect: (args) => connect(args),
    'files.read': ({ path, options }, handle) => handle.files.read(path, options),
    'files.write': ({ path, data, options }, handle) => handle.files.write(path, data, options),
    stop: settled((handle) => handle.stop()),
    destroy: ({ id }, handle) =>
      handle ? handle.destroy().then(() => handle) : machines.deleteMachine(id),
    restart: settled((handle, { options }) => handle.restart(options)),
    seal: ({ diskId }, handle) => handle.seal(diskId),
    fork: (args, handle) => forkMachine(machines, args, handle),
    snapshot: ({ name, options }, handle) => handle.snapshot(name, options),
    commit: ({ tag, options }, handle) => handle.commit(tag, options),
    listSnapshots: () => machines.listSnapshots(),
    openSnapshot: ({ snapshot }) => machines.openSnapshot(snapshot),
    removeSnapshot: ({ snapshot }) => machines.removeSnapshot(snapshot),
    restore: ({ snapshot, options }) => machines.restore(snapshot, options),
    createVolume: ({ name, path }) =>
      machines.createVolume(name, path === undefined ? {} : { path }),
    openVolume: ({ volume }) => machines.openVolume(volume),
    removeVolume: ({ volume }) => machines.removeVolume(volume),
    'images.load': ({ path, tag }) =>
      machines.loadImage(path, tag === undefined ? undefined : { tag }),
    'images.save': ({ image, path }) => machines.saveImage(image, path),
    'images.list': () => machines.listImages(),
    'images.inspect': ({ image }) => machines.inspectImage(image),
    'images.tag': ({ image, tag }) => machines.tagImage(image, tag),
    'images.remove': ({ image }) => machines.removeImage(image),
    'images.pull': ({ reference, platform }) =>
      machines.pullImage(reference, platform === undefined ? undefined : { platform }),
    'images.prune': () => machines.pruneImages(),
    buildImage: (args) => build(client, args),
  };
}

/**
 * What a failed call tells about the host's reason. A refusal before any request is an
 * `invalid_argument` of the caller.
 * @param {unknown} error
 * @returns {{ reasons: string[], detail?: string, metadata?: Readonly<Record<string, string>> } | undefined} undefined: not an SDK error
 */
export function observed(error) {
  if (error instanceof MachineError) {
    return {
      reasons: error.reason ? [error.reason] : [],
      detail: error.detail,
      metadata: error.metadata,
    };
  }
  if (error instanceof MachineConfigError || error instanceof InvalidReferenceError)
    return { reasons: ['invalid_argument'] };
  if (error instanceof UnsupportedHostError) return { reasons: ['unimplemented'] };
  return undefined;
}
