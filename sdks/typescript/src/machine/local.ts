import { managedClient } from '../client/index';
import { embedded } from '../host/embedded';
import type { MachineBuilder, MachineClient, NestletClient } from '../model/client';

let current: Session | undefined;
let previous = Promise.resolve();

type Connect = Parameters<typeof managedClient>[0];

const embeddedRuntime: Connect = (signal) => {
  const dataDir = process.env.NESTLET_DATA_DIR;
  return embedded(signal, dataDir === undefined ? {} : { dataDir });
};

type Waiter = { resolve(): void; reject(error: unknown): void };

class Session {
  readonly client: NestletClient;
  readonly machines: MachineClient;
  private active = 0;
  private empty = true;
  private readonly predecessor = previous;
  private readonly snapshots = new Set<string>();
  private readonly volumes = new Set<string>();
  private waiters: Waiter[] = [];

  constructor(connect: Connect) {
    this.client = managedClient(
      async (signal) => {
        await this.predecessor;
        return connect(signal);
      },
      {
        adopted: () => {
          this.empty = false;
        },
        released: () => {
          this.empty = true;
          if (this.active === 0) return this.idle();
          const { promise, resolve, reject } = Promise.withResolvers<void>();
          this.waiters.push({ resolve, reject });
          return promise;
        },
        snapshotCreated: (id) => {
          this.snapshots.add(id);
        },
        snapshotRemoved: (id) => {
          this.snapshots.delete(id);
        },
        volumeCreated: (id) => {
          this.volumes.add(id);
        },
        volumeRemoved: (id) => {
          this.volumes.delete(id);
        },
        run: (operation) => this.run(operation),
      },
      true,
    );
    this.machines = new Proxy(this.client.machines, {
      get: (target, key, receiver) => {
        const value: unknown = Reflect.get(target, key, receiver);
        if (typeof value !== 'function') return value;
        if (key === 'builder') return (name?: string) => builder(connect, name);
        return (...args: unknown[]) =>
          this.run(() => {
            const result: unknown = Reflect.apply(value, target, args);
            return Promise.resolve(result);
          });
      },
    });
  }

  async run<T>(operation: () => Promise<T>): Promise<T> {
    this.active++;
    const result = await Promise.resolve()
      .then(operation)
      .then(
        (value) => ({ ok: true as const, value }),
        (error: unknown) => ({ ok: false as const, error }),
      );
    this.active--;
    try {
      if (this.active === 0) await this.idle();
    } catch (cleanupError) {
      if (!result.ok)
        throw new AggregateError(
          [result.error, cleanupError],
          'Nestlet operation and cleanup failed',
          { cause: cleanupError },
        );
      throw cleanupError;
    }
    if (!result.ok) throw result.error;
    return result.value;
  }

  private async idle(): Promise<void> {
    const waiters = this.waiters;
    this.waiters = [];
    try {
      if (this.empty && this.snapshots.size === 0 && this.volumes.size === 0 && current === this) {
        current = undefined;
        previous = Promise.all([this.predecessor, this.client.close()]).then(() => undefined);
        await previous;
      }
      for (const waiter of waiters) waiter.resolve();
    } catch (error) {
      for (const waiter of waiters) waiter.reject(error);
      throw error;
    }
  }
}

function session(connect: Connect): Session {
  return (current ??= new Session(connect));
}

/** A lazy builder remains usable if an earlier runtime has already closed. */
type Step = (plan: MachineBuilder) => MachineBuilder;
function builder(connect: Connect, name?: string, steps: readonly Step[] = []): MachineBuilder {
  const check = (owner = session(connect)) =>
    steps.reduce((plan, step) => step(plan), owner.client.machines.builder(name));
  const next = (step: Step) => {
    step(check());
    return builder(connect, name, [...steps, step]);
  };
  return {
    system: (disk) => next((plan) => plan.system(disk)),
    cpus: (cpus) => next((plan) => plan.cpus(cpus)),
    memoryMiB: (memory) => next((plan) => plan.memoryMiB(memory)),
    memory: (memory) => next((plan) => plan.memory(memory)),
    network: (network) => next((plan) => plan.network(network)),
    mount: (volume, path, options) => next((plan) => plan.mount(volume, path, options)),
    image: (image) => next((plan) => plan.image(image)),
    snapshot: (snapshot) => next((plan) => plan.snapshot(snapshot)),
    networkTimeoutMs: (timeout) => next((plan) => plan.networkTimeoutMs(timeout)),
    forward: (port) => next((plan) => plan.forward(port)),
    start: () => {
      const owner = session(connect);
      return owner.run(() => check(owner).start());
    },
  };
}

/** Lazily uses one private runtime for the application's local machine operations. */
export function localMachines(connect: Connect = embeddedRuntime): MachineClient {
  return session(connect).machines;
}
