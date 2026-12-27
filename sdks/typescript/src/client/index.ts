import type { HostConnection, HostConnector } from '../rpc/connection';
import type { NestletClient } from '../model/client';
import { machineClient, type Lifecycle } from '../machine/index';

const hostTimeoutMs = 15_000;

export function managedClient(
  connect: HostConnector,
  lifecycle?: Lifecycle,
  embedded = false,
): NestletClient {
  const closing = new AbortController();
  let host: Promise<HostConnection> | undefined;
  let closePromise: Promise<void> | undefined;
  const hostOf = () => {
    if (!host) {
      const attempt = connect(AbortSignal.timeout(hostTimeoutMs));
      host = attempt;
      void attempt.catch(() => {
        if (host === attempt) host = undefined;
      });
    }
    return host;
  };
  const machines = machineClient(hostOf, closing.signal, lifecycle, embedded);
  return {
    machines: machines.client,
    close() {
      if (closePromise) return closePromise;
      closing.abort(new Error('Client is closed'));
      return (closePromise = closeClient());
    },
  };

  async function closeClient(): Promise<void> {
    const errors: unknown[] = [];
    try {
      await machines.close();
    } catch (error) {
      errors.push(error);
    }
    if (host) {
      try {
        await (await host).close();
      } catch (error) {
        errors.push(error);
      }
    }
    if (errors.length) throw new AggregateError(errors, 'Client close failed');
  }
}
