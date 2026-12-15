import type { MachineReply } from '../facade/machine';
import type { MachinesApi } from '../rpc/connection';

// Used when the host does not state its lease.
const unknownIntervalMs = 1000;
const minIntervalMs = 100;

/**
 * Renews a machine's host lease, one request at a time, until `stop` is called or the client
 * closes. The host is authoritative: a failed renewal is retried on the next tick.
 */
export function renewal(
  transport: { readonly machines: () => Promise<MachinesApi>; readonly signal: AbortSignal },
  id: string,
  leaseMs: () => Promise<number>,
  observed: (reply: MachineReply) => void,
): () => void {
  let timer: NodeJS.Timeout | undefined;
  let stopped = false;
  const stop = () => {
    stopped = true;
    clearTimeout(timer);
  };
  const schedule = (ms: number) => {
    if (stopped) return;
    timer = setTimeout(() => void tick(ms), ms);
    timer.unref();
  };
  async function tick(ms: number) {
    try {
      const reply = await (await transport.machines()).renew(id, transport.signal);
      if (stopped) return;
      observed(reply);
      if (reply.state === 'destroyed') {
        stop();
        return;
      }
    } catch {
      // Retried next tick; an operation on a machine the host reclaimed fails on its own.
    }
    schedule(ms);
  }
  transport.signal.addEventListener('abort', stop, { once: true });
  void leaseMs()
    .catch(() => 0)
    .then((ms) => schedule(ms > 0 ? Math.max(minIntervalMs, ms / 3) : unknownIntervalMs));
  return stop;
}
