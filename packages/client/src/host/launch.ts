import { chmod } from 'node:fs/promises';
import { Effect, Result, Scope } from 'effect';
import { HostRpcError, type HostConnection } from '../rpc/connection.js';
import type { NestletClientOptions } from '../model.js';
import { validate } from './config.js';
import { HostResources } from './lifecycle.js';
import { checkPermissions, waitForHost, writeConfig } from './startup.js';

async function failStartup(
  error: unknown,
  signal: AbortSignal,
  owned: HostResources,
): Promise<never> {
  const startupError =
    error instanceof HostRpcError || signal.aborted
      ? error
      : new Error('Nestlet host startup failed');
  try {
    await owned.close(false);
  } catch (cleanupError) {
    throw new AggregateError(
      [startupError, cleanupError],
      'Nestlet host startup and cleanup failed',
      { cause: cleanupError },
    );
  }
  throw startupError;
}

export async function launch(
  host: Extract<NestletClientOptions, { host: unknown }>['host'],
  signal: AbortSignal,
): Promise<HostConnection> {
  await validate(host);
  signal.throwIfAborted();
  const owned = new HostResources();
  let failed = false;
  const acquire = Effect.gen(function* () {
    const directory = yield* owned.directory;
    const { config, socket } = yield* Effect.tryPromise({
      try: async () => {
        await chmod(directory, 0o700);
        const paths = await writeConfig(host, directory);
        signal.throwIfAborted();
        return paths;
      },
      catch: (error) => error,
    });
    const child = yield* owned.process(host.executable, config, socket, () => {
      failed = true;
    });
    const connection = yield* owned.connect(socket);
    yield* Effect.tryPromise({
      try: async () => {
        await waitForHost(connection, child, signal, () => failed);
        await checkPermissions(directory, config, socket);
      },
      catch: (error) => error,
    });
    return connection;
  });
  const result = await Effect.runPromise(
    Effect.result(Effect.provideService(acquire, Scope.Scope, owned.scope)),
  );
  if (Result.isSuccess(result))
    return { ...result.success, close: ({ retain }) => owned.close(retain) };
  return failStartup(result.failure, signal, owned);
}
