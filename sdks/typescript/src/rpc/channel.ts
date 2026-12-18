import { Client, credentials, type ClientUnaryCall, type ServiceError } from '@grpc/grpc-js';
import { machinesApi } from './machines';
import { createStreams } from './streams';
import type { HostConnection } from './connection';
import { hostRpcError } from './reason';
import { MachinesService } from '../generated/machines_pb';

const probeId = '00000000-0000-4000-8000-000000000000';

function createRpc(client: Client) {
  return function rpc<Request, Response>(
    path: string,
    codec: { encode: (request: Request) => Buffer; decode: (bytes: Buffer) => Response },
    request: Request,
    options: { signal: AbortSignal; timeout?: number | undefined },
  ): Promise<Response> {
    const { signal, timeout = 1000 } = options;
    const { encode, decode } = codec;
    signal.throwIfAborted();
    return new Promise((resolve, reject) => {
      let call: ClientUnaryCall;
      const abort = () => call.cancel();
      try {
        call = client.makeUnaryRequest<Request, Response>(
          path,
          encode,
          decode,
          request,
          { deadline: Date.now() + timeout },
          (error: ServiceError | null, response?: Response) => {
            signal.removeEventListener('abort', abort);
            if (signal.aborted) reject(signal.reason);
            else if (error) reject(hostRpcError(error));
            else if (response === undefined) reject(new Error('Invalid Nestlet RPC response'));
            else resolve(response);
          },
        );
        signal.addEventListener('abort', abort, { once: true });
        if (signal.aborted) call.cancel();
      } catch {
        signal.removeEventListener('abort', abort);
        reject(new Error('Invalid Nestlet RPC request or response'));
      }
    });
  };
}

export function channel(socketPath: string): HostConnection {
  const client = new Client(`unix:${socketPath}`, credentials.createInsecure());
  const machines = machinesApi(createRpc(client), createStreams(client));
  return {
    socketPath,
    machines,
    probe: (signal) =>
      machines.call(MachinesService.method.getMachine, { machineId: probeId }, signal, 250),
    async close() {
      client.close();
    },
  };
}
