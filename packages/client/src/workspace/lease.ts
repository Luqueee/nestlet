import { Effect, Fiber, Result } from 'effect';
import type { HostConnection } from '../rpc/connection.js';
import type { WorkspaceLease, WorkspaceStatus } from '../model.js';
import { callEffect, cleanup, delay, intervalMs, run } from './operations.js';

const readyMs = 30_000;

function terminal(status: WorkspaceStatus): Error | undefined {
  if (
    status.state === 'failed' ||
    status.state === 'cleanup-failed' ||
    status.state === 'releasing' ||
    status.state === 'released'
  ) {
    const reported = status.primaryFailure ? `; host reported ${status.primaryFailure}` : '';
    return new Error(`Workspace is ${status.state}${reported}`);
  }
  return undefined;
}

function validEndpoint(
  endpoint: WorkspaceStatus['endpoint'],
): endpoint is NonNullable<WorkspaceStatus['endpoint']> {
  return (
    !!endpoint &&
    endpoint.host === '127.0.0.1' &&
    Number.isInteger(endpoint.port) &&
    endpoint.port >= 1 &&
    endpoint.port <= 65535
  );
}

/** The host rejects renewal once it ends a workspace; ask why so the failure names the reason. */
function failRenewal(
  connection: HostConnection,
  id: string,
  stop: AbortSignal,
  state: { set: (status: WorkspaceStatus) => void; fail: (error: Error) => void },
): Effect.Effect<void> {
  return Effect.gen(function* () {
    const observed = yield* Effect.result(
      callEffect(stop, (signal) => connection.inspect(id, signal)),
    );
    const status = Result.isSuccess(observed) ? observed.success : undefined;
    if (status) state.set(status);
    state.fail((status && terminal(status)) ?? new Error(`Workspace renewal failed (${id})`));
  });
}

function monitorRenewal(
  connection: HostConnection,
  id: string,
  stop: AbortSignal,
  state: { set: (status: WorkspaceStatus) => void; fail: (error: Error) => void },
): Effect.Effect<void> {
  return Effect.gen(function* () {
    while (!stop.aborted) {
      const result = yield* Effect.result(
        callEffect(stop, (signal) => connection.renew(id, signal)),
      );
      if (Result.isFailure(result) || !Number.isFinite(result.success) || result.success <= 0) {
        if (!stop.aborted) yield* failRenewal(connection, id, stop, state);
        return;
      }
      yield* Effect.sleep(Math.max(1, Math.min(intervalMs, result.success / 3)));
    }
  });
}

function monitorStatus(
  connection: HostConnection,
  id: string,
  stop: AbortSignal,
  state: {
    get: () => WorkspaceStatus;
    set: (status: WorkspaceStatus) => void;
    fail: (error: Error) => void;
  },
): Effect.Effect<void> {
  return Effect.gen(function* () {
    const initialFailure = terminal(state.get());
    if (initialFailure) {
      state.fail(initialFailure);
      return;
    }
    while (!stop.aborted) {
      const result = yield* Effect.result(
        callEffect(stop, (signal) => connection.inspect(id, signal)),
      );
      if (Result.isFailure(result)) {
        if (!stop.aborted) state.fail(new Error(`Workspace observation lost (${id})`));
        return;
      }
      state.set(result.success);
      const error = terminal(result.success);
      if (error) {
        state.fail(error);
        return;
      }
      yield* Effect.sleep(intervalMs);
    }
  });
}

async function ready(
  state: {
    status: () => WorkspaceStatus;
    failure: () => Error | undefined;
    releasing: () => boolean;
    failed: Promise<never>;
  },
  options?: { readonly signal?: AbortSignal },
): Promise<NonNullable<WorkspaceStatus['endpoint']>> {
  const signal = AbortSignal.any([
    options?.signal ?? new AbortController().signal,
    AbortSignal.timeout(readyMs),
  ]);
  while (true) {
    signal.throwIfAborted();
    const failure = state.failure();
    if (failure) throw failure;
    if (state.releasing()) throw new Error('Workspace is releasing');
    const status = state.status();
    if (status.state === 'running') {
      const endpoint = status.endpoint;
      if (!validEndpoint(endpoint))
        throw new Error('Workspace returned an invalid loopback endpoint');
      return endpoint;
    }
    await Promise.race([delay(intervalMs, signal), state.failed]);
  }
}

async function release(
  connection: HostConnection,
  id: string,
  monitoring: Fiber.Fiber<never>,
  state: {
    stop: AbortController;
    set: (status: WorkspaceStatus) => void;
    uncertain: (error: unknown) => void;
    onRelease: () => void;
  },
): Promise<void> {
  state.stop.abort();
  await run(Fiber.interrupt(monitoring));
  try {
    await cleanup(connection, id, state.set);
  } catch (error) {
    state.uncertain(error);
    throw error;
  } finally {
    state.onRelease();
  }
}

function monitor(
  connection: HostConnection,
  id: string,
  signal: AbortSignal,
  state: {
    get: () => WorkspaceStatus;
    set: (status: WorkspaceStatus) => void;
    fail: (error: Error) => void;
  },
): Fiber.Fiber<never> {
  // The lease owns this root fiber; interrupting it closes the scope and joins both monitors.
  return Effect.runFork(
    Effect.scoped(
      Effect.gen(function* () {
        yield* Effect.forkScoped(monitorStatus(connection, id, signal, state));
        yield* Effect.forkScoped(monitorRenewal(connection, id, signal, state));
        return yield* Effect.never;
      }),
    ),
  );
}

export function lease(
  connection: HostConnection,
  id: string,
  initial: WorkspaceStatus,
  callbacks: { onRelease: () => void; uncertain: (error: unknown) => void },
): WorkspaceLease {
  let status = initial;
  let failure: Error | undefined;
  let rejectFailed!: (error: Error) => void;
  const failed = new Promise<never>((_, reject) => {
    rejectFailed = reject;
  });
  void failed.catch(() => {});
  const stop = new AbortController();
  let releasePromise: Promise<void> | undefined;
  const fail = (error: Error) => {
    if (!failure && !stop.signal.aborted) {
      failure = error;
      rejectFailed(error);
      stop.abort();
    }
  };
  const setStatus = (value: WorkspaceStatus) => {
    status = value;
  };
  const monitoring = monitor(connection, id, stop.signal, {
    get: () => status,
    set: setStatus,
    fail,
  });
  return {
    id,
    get status() {
      return status;
    },
    failed,
    ready: (options) =>
      ready(
        { status: () => status, failure: () => failure, releasing: () => !!releasePromise, failed },
        options,
      ),
    release() {
      return (releasePromise ??= release(connection, id, monitoring, {
        stop,
        set: setStatus,
        ...callbacks,
      }));
    },
  };
}
