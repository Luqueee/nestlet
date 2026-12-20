import { spawn, type ChildProcess } from 'node:child_process';
import { accessSync, constants, existsSync } from 'node:fs';
import { lstat, mkdtemp, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { delimiter, dirname, join } from 'node:path';
import { Readable } from 'node:stream';
import { channel } from '../rpc/channel';
import type { HostConnection } from '../rpc/connection';
import { HostSetupError } from './errors';

const timeoutMs = 20_000;

class StartupError extends Error {
  constructor(
    code: string,
    message: string,
    readonly clean: boolean,
  ) {
    super(`Nestlet host startup failed (${code}): ${message}`);
  }
}

function startupFailure(record: object): StartupError | undefined {
  if (
    'code' in record &&
    typeof record.code === 'string' &&
    'message' in record &&
    typeof record.message === 'string' &&
    'cleanup' in record
  )
    return new StartupError(
      record.code,
      record.message,
      record.cleanup === 'none' || record.cleanup === 'confirmed',
    );
  return undefined;
}
function parseReady(line: string): void {
  const record: unknown = JSON.parse(line);
  if (typeof record !== 'object' || record === null || !('status' in record))
    throw new Error('Invalid Nestlet readiness response');
  if (record.status === 'ready') return;
  if (record.status === 'error') {
    const error = startupFailure(record);
    if (error) throw error;
  }
  throw new Error('Invalid Nestlet readiness response');
}
function ready(child: ChildProcess, signal: AbortSignal): Promise<void> {
  const output = child.stdio[4];
  if (!(output instanceof Readable)) throw new Error('Nestlet readiness pipe is unavailable');
  output.setEncoding('utf8');
  const { promise, resolve, reject } = Promise.withResolvers<void>();
  let buffer = '';
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(timeoutMs)]);
  const done = (error?: unknown) => {
    output.removeListener('data', data);
    output.removeListener('end', ended);
    child.removeListener('error', failed);
    deadline.removeEventListener('abort', aborted);
    if (error === undefined) resolve();
    else reject(error);
  };
  const failed = (error: Error) => done(error);
  const ended = () => done(new Error('Nestlet host closed readiness before responding'));
  const aborted = () => done(deadline.reason);
  const data = (chunk: string) => {
    buffer += chunk;
    if (Buffer.byteLength(buffer) > 4096) return done(new Error('Nestlet readiness exceeds 4 KiB'));
    const end = buffer.indexOf('\n');
    if (end < 0) return;
    try {
      parseReady(buffer.slice(0, end));
      return done();
    } catch (error) {
      return done(error);
    }
  };
  output.on('data', data);
  output.once('end', ended);
  child.once('error', failed);
  deadline.addEventListener('abort', aborted, { once: true });
  if (deadline.aborted) aborted();
  return promise;
}

function shutdown(child: ChildProcess, lifetime: Socket, directory: string) {
  const { promise: exited, resolve: onExit } = Promise.withResolvers<number | null>();
  child.once('close', onExit);
  return async (startupClean = false): Promise<void> => {
    lifetime.end();
    const { promise: timedOut, resolve: timeout } = Promise.withResolvers<false>();
    const timer = setTimeout(() => timeout(false), timeoutMs);
    const status = await Promise.race([exited, timedOut]);
    clearTimeout(timer);
    if (status === false || status === 70 || (status !== 0 && !startupClean)) {
      child.unref();
      throw new Error(`Nestlet host shutdown was not confirmed; retained directory: ${directory}`);
    }
    await rm(directory, { recursive: true, force: true });
  };
}
function managedConnection(
  connection: HostConnection,
  child: ChildProcess,
  directory: string,
  stop: (startupClean?: boolean) => Promise<void>,
): HostConnection {
  let closing: Promise<void> | undefined;
  return {
    ...connection,
    close: () => {
      if (closing) return closing;
      closing = (async () => {
        const errors: unknown[] = [];
        try {
          await connection.close();
        } catch (error) {
          errors.push(error);
        }
        try {
          await stop();
        } catch (error) {
          errors.push(error);
        }
        if (errors.length) throw new AggregateError(errors, 'Nestlet host cleanup failed');
      })();
      return closing;
    },
  };
}
/** The system host's socket and the only user id allowed to own it and its directory. */
export interface SystemSocket {
  path: string;
  uid: number;
}
export const systemHost: SystemSocket = { path: '/run/nestlet/host.sock', uid: 0 };

/** `undefined` when nothing is at the system socket, `true` when root owns it, else why it is refused. */
export async function systemTrust(system: SystemSocket): Promise<string | true | undefined> {
  let directory, file;
  try {
    [directory, file] = await Promise.all([lstat(dirname(system.path)), lstat(system.path)]);
  } catch {
    return undefined;
  }
  // The socket itself is mode 0666 by design: only its owner counts.
  if (!directory.isDirectory() || directory.uid !== system.uid || (directory.mode & 0o022) !== 0)
    return 'its directory must be owned by root and not writable by others';
  if (!file.isSocket() || file.uid !== system.uid) return 'it must be a socket owned by root';
  return true;
}

/** A setup error, with the refusal of the system socket when that is why no host was found. */
export function refusalNoted(
  error: unknown,
  system: SystemSocket,
  trust: string | true | undefined,
) {
  if (typeof trust !== 'string' || !(error instanceof HostSetupError)) return error;
  return new HostSetupError(
    `${error.message} (refused the system host socket ${system.path}: ${trust})`,
    { cause: error },
  );
}

const setupMessage =
  'nestlet-host was not found on PATH and no engine is available: install Nestlet and run `nestlet setup`';

/** The command and leading arguments that start a host: an installed `nestlet-host` on PATH first (a system install is never shadowed), else the engine package, else undefined. Nothing is downloaded. */
export function hostCommand(
  path: string | undefined,
  resolve: (id: string) => string = createRequire(import.meta.url).resolve,
): { command: string; args: string[] } | undefined {
  for (const entry of (path ?? '').split(delimiter)) {
    if (!entry) continue;
    try {
      accessSync(join(entry, 'nestlet-host'), constants.X_OK);
      return { command: 'nestlet-host', args: [] };
    } catch {
      // Not in this entry.
    }
  }
  try {
    const engine = dirname(resolve('@nestlet/engine-linux-x64/package.json'));
    const command = join(engine, 'bin', 'nestlet-host');
    if (existsSync(command)) return { command, args: ['--engine', engine] };
  } catch {
    // The engine package is not installed.
  }
  return undefined;
}

/** A missing `nestlet-host`, or a host that says assets or KVM are missing, is a setup problem. */
function setupProblem(error: unknown): unknown {
  if (error instanceof Error && 'code' in error && error.code === 'ENOENT')
    return new HostSetupError(setupMessage, { cause: error });
  if (error instanceof StartupError && error.message.includes('nestlet setup'))
    return new HostSetupError(error.message, { cause: error });
  return error;
}

/** Start one Rust-managed host. The pipe, rather than a PID, owns its lifetime. */
export async function launchManaged(signal: AbortSignal): Promise<HostConnection> {
  signal.throwIfAborted();
  const found = hostCommand(process.env.PATH);
  if (!found) throw new HostSetupError(setupMessage);
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-'));
  const socket = join(directory, 'host.sock');
  const child = spawn(found.command, [...found.args, '--managed', '--socket', socket], {
    stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'],
    shell: false,
  });
  child.on('error', () => undefined);
  const lifetime = child.stdio[3];
  if (!(lifetime instanceof Socket)) {
    child.kill();
    throw new Error(`Nestlet lifetime pipe is unavailable; retained directory: ${directory}`);
  }
  const stop = shutdown(child, lifetime, directory);
  try {
    await ready(child, signal);
    signal.throwIfAborted();
    child.unref();
    lifetime.unref();
    return managedConnection(channel(socket), child, directory, stop);
  } catch (error) {
    try {
      await stop((error instanceof StartupError && error.clean) || child.pid === undefined);
    } catch (cleanupError) {
      throw new AggregateError(
        [setupProblem(error), cleanupError],
        'Nestlet host startup and cleanup failed',
        { cause: cleanupError },
      );
    }
    throw setupProblem(error);
  }
}
