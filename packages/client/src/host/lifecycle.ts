import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Effect, Exit, Scope } from 'effect';
import { channel } from '../rpc/channel.js';

async function stop(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null || child.pid === undefined) return;
  const { promise, resolve, reject } = Promise.withResolvers<void>();
  const timer = setTimeout(() => {
    child.removeListener('close', closed);
    reject(new Error('Nestlet host shutdown was not confirmed'));
  }, 5000);
  const closed = () => {
    clearTimeout(timer);
    resolve();
  };
  child.once('close', closed);
  if (!child.kill('SIGTERM')) {
    child.removeListener('close', closed);
    clearTimeout(timer);
    if (child.exitCode !== null || child.signalCode !== null) resolve();
    else reject(new Error('Nestlet host shutdown was not confirmed'));
  }
  await promise;
}

export class HostResources {
  readonly scope = Scope.makeUnsafe();
  private readonly errors: unknown[] = [];
  private retain = false;
  private closed: Promise<void> | undefined;

  readonly directory = Effect.acquireRelease(
    Effect.tryPromise({ try: () => mkdtemp(join(tmpdir(), 'nestlet-')), catch: (error) => error }),
    (path) =>
      Effect.promise(async () => {
        if (this.retain) return;
        try {
          await rm(path, { recursive: true, force: true });
        } catch {
          this.errors.push(new Error('Cannot remove Nestlet private directory'));
        }
      }),
  );

  process(executable: string, config: string, socket: string, failed: () => void) {
    return Effect.acquireRelease(
      Effect.tryPromise({
        try: async () => {
          const child = spawn(executable, [config], { stdio: 'ignore', shell: false });
          child.on('error', failed);
          return child;
        },
        catch: (error) => error,
      }),
      (child) =>
        Effect.promise(async () => {
          if (!this.retain) {
            try {
              await stop(child);
            } catch {
              this.retain = true;
              this.errors.push(
                new Error(`Nestlet host shutdown was not confirmed; retained socket: ${socket}`),
              );
            }
          }
          if (this.retain) child.unref();
        }),
    );
  }

  connect(socket: string) {
    return Effect.acquireRelease(
      Effect.tryPromise({ try: async () => channel(socket), catch: (error) => error }),
      (value) =>
        Effect.promise(async () => {
          try {
            await value.close({ retain: this.retain });
          } catch (error) {
            this.errors.push(error);
          }
        }),
    );
  }

  close(keep: boolean): Promise<void> {
    if (this.closed) return this.closed;
    this.retain = keep;
    this.closed = Effect.runPromise(Scope.close(this.scope, Exit.void)).then(() => {
      if (this.errors.length === 1) throw this.errors[0];
      if (this.errors.length > 1)
        throw new AggregateError(this.errors, 'Nestlet host cleanup failed');
    });
    return this.closed;
  }
}
