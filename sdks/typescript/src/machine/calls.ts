import { randomUUID } from 'node:crypto';
import type { HostCapabilities } from '../facade/capabilities';
import type { ExecResult } from '../facade/exec';
import { toExecResult } from '../facade/exec_wire';
import type { MachineReply } from '../facade/machine';
import { toMachineReply } from '../facade/machine_wire';
import type { ExecOptions, RestartOptions } from '../facade/machines';
import type { SystemDisk } from '../facade/system_disk';
import { toSystemDisk } from '../facade/system_disk_wire';
import { MachinesService } from '../generated/machines_pb';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors';
import { machineFiles } from './files';
import { nonEmpty, u32 } from './references';
import type { Transport } from './transport';

interface Context {
  readonly t: Transport;
  readonly id: string;
  readonly done: (reply: MachineReply) => void;
}

type Machines = Awaited<ReturnType<Transport['machines']>>;
type WireMachine = Parameters<typeof toMachineReply>[0];

/** A call whose reply is this machine as the host sees it. */
const asReply = (
  { t, id }: Context,
  operation: string,
  send: (m: Machines) => Promise<WireMachine>,
) => mapped(operation, async () => toMachineReply(await send(await t.machines()), id));

function shellOrArgv(
  field: string,
  value: readonly string[] | string,
): { shell: string } | { argv: readonly string[] } {
  if (typeof value === 'string') {
    if (!value) throw new MachineConfigError(field, 'shell command must not be empty');
    return { shell: value };
  }
  const items: readonly unknown[] = Array.isArray(value) ? value : [];
  const argv = items.filter((item): item is string => typeof item === 'string');
  if (!argv.length || argv.length !== items.length)
    throw new MachineConfigError(field, 'argv must be a non-empty array of strings');
  return { argv };
}

async function exec(
  { t, id }: Context,
  command: readonly string[] | string,
  options: ExecOptions,
): Promise<ExecResult> {
  const commandValue = shellOrArgv('command', command);
  const request = {
    machineId: id,
    argv: 'argv' in commandValue ? [...commandValue.argv] : [],
    shell: 'shell' in commandValue ? commandValue.shell : '',
    timeoutMs: u32('timeoutMs', options.timeoutMs),
    maxOutputBytes: u32('maxOutputBytes', options.maxOutputBytes),
  };
  return mapped('exec', async () =>
    toExecResult(
      await (
        await t.machines()
      ).call(
        MachinesService.method.execMachineCommand,
        request,
        t.signal,
        (request.timeoutMs || 600_000) + 30_000,
      ),
    ),
  );
}

async function seal({ t, id, done }: Context, diskId: string): Promise<SystemDisk> {
  const request = { machineId: id, diskId: nonEmpty('diskId', diskId), requestId: randomUUID() };
  const result = await mapped('seal', async () =>
    toSystemDisk(
      await (
        await t.machines()
      ).call(MachinesService.method.sealMachine, request, t.signal, 300_000),
    ),
  );
  // The result exists already; a failed read must not hide it.
  const again = await t
    .machines()
    .then((api) => api.call(MachinesService.method.getMachine, { machineId: id }, t.signal, 5000))
    .catch(() => undefined);
  if (again) done(toMachineReply(again, id));
  return result;
}

/** One shared destroy: a failure clears it so another call can retry. */
function destroyOnce(cx: Context): () => Promise<void> {
  let pending: Promise<void> | undefined;
  // The SDK client closing is when machines get destroyed, so it must not cancel the call.
  const detached = new AbortController().signal;
  return () =>
    (pending ??= asReply(cx, 'destroy', async (m) =>
      m.call(MachinesService.method.deleteMachine, { machineId: cx.id }, detached, 60_000),
    ).then(cx.done, (error: unknown) => {
      pending = undefined;
      throw error;
    }));
}

async function restart(cx: Context, options: RestartOptions): Promise<void> {
  const signal = options.signal ? AbortSignal.any([cx.t.signal, options.signal]) : cx.t.signal;
  const startTimeoutMs = u32('startTimeoutMs', options.startTimeoutMs);
  const request = { machineId: cx.id, startTimeoutMs, requestId: randomUUID() };
  const deadline = Math.max(180_000, startTimeoutMs + 30_000);
  cx.done(
    await asReply(cx, 'restart', async (m) =>
      m.call(MachinesService.method.restartMachine, request, signal, deadline),
    ),
  );
}

const inspect =
  ({ t, id }: Context) =>
  async (m: Machines) =>
    m.call(MachinesService.method.getMachine, { machineId: id }, t.signal, 5000);

const stop =
  ({ t, id }: Context) =>
  async (m: Machines) =>
    m.call(MachinesService.method.stopMachine, { machineId: id }, t.signal, 60_000);

/** Operations on one machine, bound to its handle; `done` takes over the state a reply reports. */
export function machineCalls(
  t: Transport,
  id: string,
  done: (reply: MachineReply) => void,
  negotiate: () => Promise<HostCapabilities>,
) {
  const cx = { t, id, done };
  const gate = async (operation: string, capability: keyof HostCapabilities) => {
    const capabilities = await negotiate();
    if (!capabilities[capability]) throw new MachineError(operation, failedPrecondition);
    return capabilities;
  };
  return {
    /** Returns a machine as the host last observed it. */
    async refresh(): Promise<void> {
      done(await asReply(cx, 'inspect', inspect(cx)));
    },
    /** Runs one command as guest root and returns when it ends or a bound is hit. */
    async exec(
      command: readonly string[] | string,
      options: ExecOptions = {},
    ): Promise<ExecResult> {
      return exec(cx, command, options);
    },
    /** Powers the guest off gracefully and keeps the machine's disk under the host. */
    async stop(): Promise<void> {
      done(await asReply(cx, 'stop', stop(cx)));
    },
    /** Gracefully shuts down and publishes the machine's overlay as a new generation. */
    async seal(diskId: string): Promise<SystemDisk> {
      return seal(cx, diskId);
    },
    /** Stops the machine if needed and discards everything it owns. Idempotent. */
    destroy: destroyOnce(cx),
    /**
     * Boot a STOPPED machine again from the disks it kept: a cold boot, so memory and processes
     * are gone and the disk is as the guest left it. The machine keeps its id and name. Only a
     * machine that never had a volume can restart (FAILED_PRECONDITION otherwise).
     * A failed boot leaves the machine STOPPED with its disks, ready for another try.
     */
    async restart(options: RestartOptions = {}): Promise<void> {
      return restart(cx, options);
    },
    files: machineFiles(t, id, gate),
  };
}
