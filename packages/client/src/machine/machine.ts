import type { MachineFiles } from '../model/files';
import type {
  ForkOptions,
  Machine,
  RestoreReport,
  Snapshot,
  SnapshotOptions,
  SystemDisk,
} from '../model/core';
import type { ExecOptions } from '../model/exec';
import type { Image, ImageOptions } from '../model/images';
import type { RestartOptions } from '../model/restart';
import type { MachineReply } from '../facade/machine';
import type { MachinesApi } from '../rpc/connection';
import { MachineConfigError, mapped } from './errors';
import { tracked } from './observation';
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
  done: (reply: MachineReply) => void,
): Promise<SystemDisk> {
  if (typeof diskId !== 'string' || !diskId)
    throw new MachineConfigError('diskId', 'must be a non-empty string');
  const disk = await mapped('seal', async () => (await machines()).seal(id, diskId, signal));
  // The generation exists already; a failed refresh must not hide it.
  const refreshed = await machines()
    .then((api) => api.inspect(id, signal))
    .catch(() => undefined);
  if (refreshed) done(refreshed);
  return disk;
}

async function refresh(
  { machines, signal }: Transport,
  id: string,
  done: (reply: MachineReply) => void,
) {
  done(await mapped('inspect', async () => (await machines()).inspect(id, signal)));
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

const identity = ({ name, imageDigest }: MachineReply) => ({
  ...(name ? { name } : {}),
  ...(imageDigest ? { imageDigest } : {}),
});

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
  const view = tracked(initial);
  const adopt = (done: MachineReply) => {
    view.adopt(done);
    if (view.state !== 'destroyed') return;
    stopRenewal();
    onDestroyed(result);
  };
  const stopRenewal = renewal(transport, id, ops.leaseMs, (reply) =>
    reply.state === 'destroyed' ? adopt(reply) : view.renewed(reply),
  );
  const destroyOnce = destroyer(transport, id, adopt);
  const result: Machine = {
    id,
    ...identity(initial),
    get state() {
      return view.state;
    },
    get mounts() {
      return view.mounts;
    },
    get ip() {
      return view.network?.address;
    },
    get network() {
      return view.network;
    },
    refresh: () => refresh(transport, id, adopt),
    exec: (value, options) => exec(transport, id, value, options),
    files: ops.files(id),
    stop: () => stop(transport, id, adopt),
    restart: (options) => restart(transport, id, options, adopt),
    fork: (options) => ops.fork(result, options),
    snapshot: (name, options) => ops.snapshot(result, name, options),
    commit: (tag, options) => ops.commit(result, tag, options),
    ...report(initial.restored),
    seal: (diskId) => seal(transport, id, diskId, adopt),
    destroy: () => (view.state === 'destroyed' ? Promise.resolve() : destroyOnce()),
    [Symbol.asyncDispose]: () => result.destroy(),
  };
  return result;
}
