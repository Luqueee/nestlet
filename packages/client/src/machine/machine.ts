import type { ExecOptions, ForkOptions, Machine, MachineState, SystemDisk } from '../model.js';
import type { MachinesApi } from '../rpc/connection.js';
import { MachineConfigError, mapped } from './errors.js';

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
): Promise<{ disk: SystemDisk; state?: MachineState }> {
  if (typeof diskId !== 'string' || !diskId)
    throw new MachineConfigError('diskId', 'must be a non-empty string');
  const disk = await mapped('seal', async () => (await machines()).seal(id, diskId, signal));
  // The generation exists already; a failed refresh must not hide it.
  const refreshed = await machines()
    .then((api) => api.inspect(id, signal))
    .catch(() => undefined);
  return { disk, ...(refreshed ? { state: refreshed.state } : {}) };
}

export function machineHandle(
  transport: Transport,
  initial: { id: string; state: MachineState; name?: string },
  onDestroyed: (machine: Machine) => void,
  fork: (source: Machine, options?: ForkOptions) => Promise<Machine>,
): Machine {
  const { signal } = transport;
  const { id } = initial;
  let state = initial.state;
  let destroying: Promise<void> | undefined;
  const api = () => transport.machines();
  const result: Machine = {
    id,
    ...(initial.name ? { name: initial.name } : {}),
    get state() {
      return state;
    },
    exec: (value, options) => exec(transport, id, value, options),
    async stop() {
      state = (await mapped('stop', async () => (await api()).stop(id, signal))).state;
    },
    fork: (options) => fork(result, options),
    async seal(diskId) {
      const sealed = await seal(transport, id, diskId);
      state = sealed.state ?? state;
      return sealed.disk;
    },
    destroy() {
      if (state === 'destroyed') return Promise.resolve();
      // Not the client's closing signal: closing the client is when machines get destroyed.
      const uncancelled = new AbortController().signal;
      destroying ??= mapped('destroy', async () => (await api()).destroy(id, uncancelled)).then(
        (reply) => {
          state = reply.state;
          if (state === 'destroyed') onDestroyed(result);
        },
        (error: unknown) => {
          destroying = undefined;
          throw error;
        },
      );
      return destroying;
    },
    [Symbol.asyncDispose]: () => result.destroy(),
  };
  return result;
}
