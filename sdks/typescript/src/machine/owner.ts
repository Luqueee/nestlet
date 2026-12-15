import { MachinesService } from '../generated/machines_pb';
import { toMachineReply } from '../facade/machine_wire';
import type { MachineReply } from '../facade/machine';
import type { Transport } from './transport';

/**
 * Holds the owner stream of a machine, `MachinesService.OwnMachine`: the host keeps the machine alive while the
 * stream is open and reclaims it after it ends, so no timer is needed. Hand-written because the
 * stream's lifetime is the runtime's (cancellation, the client closing); the wire call is not
 * an operation of the generated facade.
 *
 * `seen` receives the machine as the host sends it, now and after each change. A stream that ends
 * on its own (the host replaced this owner or the connection dropped) leaves the host to say what
 * became of the machine: `refresh` asks it. The returned function cancels the stream.
 */
export function ownerStream(
  transport: Transport,
  id: string,
  seen: (reply: MachineReply) => void,
  refresh: () => Promise<void>,
): () => void {
  const own = new AbortController();
  const signal = AbortSignal.any([transport.signal, own.signal]);
  void (async () => {
    try {
      const api = await transport.machines();
      // No deadline: the stream lives as long as its owner.
      for await (const reply of api.download(
        MachinesService.method.ownMachine,
        { machineId: id },
        signal,
        Infinity,
      ))
        seen(toMachineReply(reply, id));
    } catch {
      // The stream is over either way; what that means for the machine is decided below.
    }
    if (!signal.aborted) await refresh().catch(() => undefined);
  })();
  return () => own.abort();
}
