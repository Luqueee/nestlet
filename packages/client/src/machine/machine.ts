import type { MachineFiles } from '../model/files';
import type {
  ForkOptions,
  Machine,
  MachineMount,
  MachineState,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
  SystemDisk,
} from '../model/core';
import type { ExecOptions } from '../model/exec';
import type { Image, ImageOptions } from '../model/images';
import type { RestartOptions } from '../model/restart';
import type { MachineReply, MachinesApi } from '../rpc/connection';
import { MachineConfigError, mapped } from './errors';
import { renewal } from './renewal';

const u32 = 0xffff_ffff;

export interface Transport {
  readonly machines: () => Promise<MachinesApi>;
  readonly signal: AbortSignal;
}

function bound(field: string, value: number | undefined): number | undefined {
  if (value !== undefined && (!Number.isInteger(value) || value < 1 || value > u32))
    throw new MachineConfigError(field, 'must be a positive 32-bit integer');
  return value;
}

function command(value: readonly string[] | string) {
  if (typeof value === 'string') {
    if (!value) throw new MachineConfigError('command', 'shell command must not be empty');
    return { shell: value };
  }
  const items: readonly unknown[] = Array.isArray(value) ? value : [];
  const argv = items.filter((item) => typeof item === 'string');
  if (!argv.length || argv.length !== items.length)
    throw new MachineConfigError('command', 'argv must be a non-empty array of strings');
  return { argv };
}

function execOptions(options: ExecOptions): ExecOptions {
  const timeoutMs = bound('timeoutMs', options.timeoutMs);
  const maxOutputBytes = bound('maxOutputBytes', options.maxOutputBytes);
  return {
    ...(timeoutMs === undefined ? {} : { timeoutMs }),
    ...(maxOutputBytes === undefined ? {} : { maxOutputBytes }),
  };
}

async function exec(
  { machines, signal }: Transport,
  id: string,
  value: readonly string[] | string,
  options: ExecOptions = {},
) {
  const request = command(value);
  const bounds = execOptions(options);
  return mapped('exec', async () => (await machines()).exec(id, request, bounds, signal));
}

async function seal(
  { machines, signal }: Transport,
  id: string,
  diskId: string,
): Promise<{ disk: SystemDisk; state?: MachineState; mounts?: readonly MachineMount[] }> {
  if (typeof diskId !== 'string' || !diskId)
    throw new MachineConfigError('diskId', 'must be a non-empty string');
  const disk = await mapped('seal', async () => (await machines()).seal(id, diskId, signal));
  // The generation exists already; a failed refresh must not hide it.
  const refreshed = await machines()
    .then((api) => api.inspect(id, signal))
    .catch(() => undefined);
  return { disk, ...(refreshed ? { state: refreshed.state, mounts: refreshed.mounts } : {}) };
}

async function stop({ machines, signal }: Transport, id: string, done: (r: MachineReply) => void) {
  done(await mapped('stop', async () => (await machines()).stop(id, signal)));
}

async function restart(
  { machines, signal }: Transport,
  id: string,
  options: RestartOptions = {},
  done: (reply: MachineReply) => void,
) {
  // Zero selects the host default.
  const timeout = bound('startTimeoutMs', options.startTimeoutMs) ?? 0;
  const cancel = options.signal ? AbortSignal.any([signal, options.signal]) : signal;
  done(await mapped('restart', async () => (await machines()).restart(id, timeout, cancel)));
}

/** Destroys at most once at a time; a failure allows another attempt. */
function destroyer(transport: Transport, id: string, done: (reply: MachineReply) => void) {
  let pending: Promise<void> | undefined;
  return () => {
    // Not the client's closing signal: closing the client is when machines get destroyed.
    const uncancelled = new AbortController().signal;
    pending ??= mapped('destroy', async () =>
      (await transport.machines()).destroy(id, uncancelled),
    ).then(done, (error: unknown) => {
      pending = undefined;
      throw error;
    });
    return pending;
  };
}

const report = (restored: RestoreReport | undefined) =>
  restored
    ? {
        restored: Object.freeze({
          clockRefreshed: restored.clockRefreshed,
          sharedIdentity: Object.freeze([...restored.sharedIdentity]),
        }),
      }
    : {};

interface Ops {
  readonly files: (id: string) => MachineFiles;
  readonly leaseMs: () => Promise<number>;
  readonly fork: (source: Machine, options?: ForkOptions) => Promise<Machine>;
  readonly commit: (source: Machine, tag: string, options?: ImageOptions) => Promise<Image>;
  readonly snapshot: (
    source: Machine,
    name: string,
    options?: SnapshotOptions,
  ) => Promise<Snapshot>;
}

export function machineHandle(
  transport: Transport,
  initial: MachineReply & { restored?: RestoreReport },
  onDestroyed: (machine: Machine) => void,
  ops: Ops,
): Machine {
  const { id } = initial;
  let { state, mounts } = initial;
  const gone = (done: MachineReply) => {
    ({ state, mounts } = done);
    if (state !== 'destroyed') return;
    stopRenewal();
    onDestroyed(result);
  };
  const stopRenewal = renewal(transport, id, ops.leaseMs, gone);
  const destroyOnce = destroyer(transport, id, gone);
  const result: Machine = {
    id,
    ...(initial.name ? { name: initial.name } : {}),
    ...(initial.imageDigest ? { imageDigest: initial.imageDigest } : {}),
    get state() {
      return state;
    },
    get mounts() {
      return mounts;
    },
    exec: (value, options) => exec(transport, id, value, options),
    files: ops.files(id),
    stop: () => stop(transport, id, (done) => ({ state, mounts } = done)),
    restart: (options) => restart(transport, id, options, (done) => ({ state, mounts } = done)),
    fork: (options) => ops.fork(result, options),
    snapshot: (name, options) => ops.snapshot(result, name, options),
    commit: (tag, options) => ops.commit(result, tag, options),
    ...report(initial.restored),
    async seal(diskId) {
      const sealed = await seal(transport, id, diskId);
      state = sealed.state ?? state;
      mounts = sealed.mounts ?? mounts;
      return sealed.disk;
    },
    destroy: () => (state === 'destroyed' ? Promise.resolve() : destroyOnce()),
    [Symbol.asyncDispose]: () => result.destroy(),
  };
  return result;
}
