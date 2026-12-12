import { Effect, Result } from 'effect';
import { HostRpcError, type HostConnection } from '../rpc/connection.js';
import type { WorkspaceStatus } from '../model.js';

const operationMs = 3_000;
export const cleanupMs = 15_000;
export const intervalMs = 500;

export function aborted(signal: AbortSignal): unknown {
  return signal.reason ?? new DOMException('Operation aborted', 'AbortError');
}

// This adapter preserves original JavaScript failures at the workspace Promise boundary.
export async function run<A>(effect: Effect.Effect<A, unknown>): Promise<A> {
  const result = await Effect.runPromise(Effect.result(effect));
  if (Result.isFailure(result)) throw result.failure;
  return result.success;
}

function cancellation(signal: AbortSignal): Effect.Effect<never, unknown> {
  return Effect.callback((resume) => {
    const cancel = () => resume(Effect.fail(aborted(signal)));
    if (signal.aborted) return cancel();
    signal.addEventListener('abort', cancel, { once: true });
    return Effect.sync(() => signal.removeEventListener('abort', cancel));
  });
}

export function delay(ms: number, signal: AbortSignal): Promise<void> {
  return run(Effect.raceFirst(Effect.sleep(ms), cancellation(signal)));
}

export function callEffect<T>(
  signal: AbortSignal,
  fn: (signal: AbortSignal) => Promise<T>,
  timeout = operationMs,
): Effect.Effect<T, unknown> {
  const operation = Effect.tryPromise({
    try: (fiberSignal) => {
      const combined = AbortSignal.any([signal, fiberSignal]);
      combined.throwIfAborted();
      return fn(combined);
    },
    catch: (error) => error,
  });
  return Effect.timeoutOrElse(Effect.raceFirst(operation, cancellation(signal)), {
    duration: timeout,
    orElse: () =>
      Effect.fail(new DOMException('The operation was aborted due to timeout', 'TimeoutError')),
  });
}

export function call<T>(
  signal: AbortSignal,
  fn: (signal: AbortSignal) => Promise<T>,
  timeout = operationMs,
): Promise<T> {
  return run(callEffect(signal, fn, timeout));
}

async function releaseAttempt(
  connection: HostConnection,
  id: string,
  deadline: AbortSignal,
): Promise<WorkspaceStatus | undefined> {
  try {
    return await call(deadline, (signal) => connection.release(id, signal));
  } catch (error) {
    if (
      deadline.aborted ||
      !(
        (error instanceof HostRpcError && [4, 8, 10, 13, 14].includes(error.code)) ||
        (error instanceof DOMException && error.name === 'TimeoutError')
      )
    )
      throw error;
    return undefined;
  }
}

function unconfirmedRelease(
  connection: HostConnection,
  id: string,
  observed: { status: WorkspaceStatus | undefined; failure: string | undefined },
  error: unknown,
): Error {
  const cause = error instanceof HostRpcError ? error : undefined;
  const code = cause ? `; gRPC ${cause.code}` : '';
  const state = observed.status ? `; last state ${observed.status.state}` : '';
  const failure = observed.failure ? `; ${observed.failure}` : '';
  return new Error(
    `Workspace release unconfirmed (${id}, ${connection.socketPath}${state}${failure}${code})`,
    { cause },
  );
}

export async function cleanup(
  connection: HostConnection,
  id: string,
  update?: (status: WorkspaceStatus) => void,
): Promise<void> {
  const deadline = AbortSignal.timeout(cleanupMs);
  let last: WorkspaceStatus | undefined;
  let cleanupFailure: string | undefined;
  try {
    while (true) {
      const status = await releaseAttempt(connection, id, deadline);
      if (!status) {
        await delay(intervalMs, deadline);
        continue;
      }
      last = status;
      cleanupFailure = status.cleanupFailure ?? cleanupFailure;
      update?.(status);
      if (status.state === 'released') return;
      await delay(intervalMs, deadline);
    }
  } catch (error) {
    throw unconfirmedRelease(connection, id, { status: last, failure: cleanupFailure }, error);
  }
}
