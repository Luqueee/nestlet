import { randomUUID } from 'node:crypto';
import type { HostConnection, HostConnector } from '../rpc/connection';
import type { WorkspaceLease, WorkspaceOptions, WorkspaceStatus } from '../model/core';
import type { NestletClient } from '../model/client';
import { aborted, call, cleanup, cleanupMs } from '../workspace/operations';
import { lease } from '../workspace/lease';
import { machineClient } from '../machine/index';

type State = {
  host: Promise<HostConnection> | undefined;
  retain: boolean;
  errors: Set<unknown>;
  acquisitions: Set<Promise<WorkspaceLease>>;
  leases: Set<WorkspaceLease>;
  closeMachines: () => Promise<void>;
};

async function closeClient(state: State): Promise<void> {
  await Promise.allSettled(state.acquisitions);
  const releases = await Promise.allSettled([...state.leases].map((item) => item.release()));
  const errors = new Set<unknown>(state.errors);
  try {
    await state.closeMachines();
  } catch (error) {
    errors.add(error);
  }
  for (const result of releases) if (result.status === 'rejected') errors.add(result.reason);
  if (state.host) {
    try {
      const host = await state.host;
      await host.close({ retain: state.retain });
    } catch (error) {
      errors.add(error);
    }
  }
  if (errors.size) throw new AggregateError([...errors], 'Client close failed');
}

async function start(
  connection: HostConnection,
  id: string,
  workspace: WorkspaceOptions,
  context: { signal: AbortSignal; state: State },
): Promise<WorkspaceStatus> {
  try {
    return await call(context.signal, (s) => connection.start(id, workspace, s));
  } catch (primary) {
    try {
      await cleanup(connection, id);
    } catch (error) {
      context.state.retain = true;
      context.state.errors.add(error);
      throw new AggregateError([primary, error], 'Workspace start and cleanup failed', {
        cause: error,
      });
    }
    throw primary;
  }
}

async function acquireLease(
  connectionPromise: Promise<HostConnection>,
  workspace: WorkspaceOptions,
  signal: AbortSignal,
  state: State,
): Promise<WorkspaceLease> {
  const connection = await call(signal, () => connectionPromise, cleanupMs);
  signal.throwIfAborted();
  const id = randomUUID();
  const initial = await start(connection, id, workspace, { signal, state });
  const result = lease(connection, id, initial, {
    onRelease: () => {
      state.leases.delete(result);
    },
    uncertain: (error) => {
      state.retain = true;
      state.errors.add(error);
    },
  });
  state.leases.add(result);
  if (signal.aborted) {
    try {
      await result.release();
    } catch (error) {
      throw new AggregateError([aborted(signal), error], 'Workspace start and cleanup failed', {
        cause: error,
      });
    }
    throw aborted(signal);
  }
  return result;
}

function hostOf(connect: HostConnector, state: State): Promise<HostConnection> {
  if (!state.host) {
    const attempt = connect(AbortSignal.timeout(cleanupMs));
    state.host = attempt;
    void attempt.catch(() => {
      if (state.host === attempt) state.host = undefined;
    });
  }
  return state.host;
}

function acquire(
  context: { connect: HostConnector; closing: AbortSignal },
  state: State,
  workspace: WorkspaceOptions,
  options?: { readonly signal?: AbortSignal },
): Promise<WorkspaceLease> {
  const { closing } = context;
  if (closing.aborted) return Promise.reject(new Error('Client is closed'));
  const signal = AbortSignal.any([closing, options?.signal ?? new AbortController().signal]);
  if (signal.aborted) return Promise.reject(aborted(signal));
  const acquisition = acquireLease(hostOf(context.connect, state), workspace, signal, state);
  state.acquisitions.add(acquisition);
  void acquisition.then(
    () => state.acquisitions.delete(acquisition),
    () => state.acquisitions.delete(acquisition),
  );
  return acquisition;
}

export function managedClient(
  connect: HostConnector,
  lifecycle?: {
    adopted(): void;
    released(): Promise<void>;
    snapshotCreated(id: string): void;
    snapshotRemoved(id: string): void;
    run<T>(operation: () => Promise<T>): Promise<T>;
  },
): NestletClient {
  const closing = new AbortController();
  let closePromise: Promise<void> | undefined;
  const state: State = {
    host: undefined,
    retain: false,
    errors: new Set(),
    acquisitions: new Set(),
    leases: new Set(),
    closeMachines: () => Promise.resolve(),
  };
  const machines = machineClient(() => hostOf(connect, state), closing.signal, lifecycle);
  state.closeMachines = () => machines.close();
  return {
    machines: machines.client,
    acquire: (workspace, options) =>
      acquire({ connect, closing: closing.signal }, state, workspace, options),
    close() {
      if (closePromise) return closePromise;
      closing.abort(new Error('Client is closed'));
      return (closePromise = closeClient(state));
    },
  };
}
