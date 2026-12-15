import {
  create,
  fromBinary,
  toBinary,
  type DescMessage,
  type DescMethodUnary,
  type MessageInitShape,
  type MessageShape,
} from '@bufbuild/protobuf';
import { Client, credentials, type ClientUnaryCall, type ServiceError } from '@grpc/grpc-js';
import { machinesApi } from './machines';
import { createStreams } from './streams';
import type { HostConnection } from './connection';
import { hostRpcError } from './reason';
import type { WorkspaceFailure, WorkspaceStatus } from '../model/core';
import { WorkspacesService, type Workspace as WireStatus } from '../generated/workspaces_pb';

export const probeId = '00000000-0000-4000-8000-000000000000';

const failures = [
  'preparation',
  'workspace-start',
  'workload-start',
  'workload-exit',
  'observation-lost',
  'lease-expired',
  'cleanup',
] as const satisfies readonly WorkspaceFailure[];

function failure(value: WireStatus['primaryFailure']): WorkspaceFailure | undefined {
  if (!value) return undefined;
  const name = failures[value.kind - 1];
  if (!name) throw new Error('Invalid Nestlet failure');
  return name;
}

function checkEndpoint(endpoint: WireStatus['endpoint'], running: boolean): void {
  if (
    running
      ? !endpoint || endpoint.host !== '127.0.0.1' || endpoint.port < 1 || endpoint.port > 65535
      : endpoint !== undefined
  )
    throw new Error('Invalid Nestlet workspace endpoint');
}

function status(value: WireStatus, id: string): WorkspaceStatus {
  const states = [
    'starting',
    'running',
    'failed',
    'releasing',
    'released',
    'cleanup-failed',
  ] as const;
  const state = states[value.state - 1];
  if (value.workspaceId !== id || !state) throw new Error('Invalid Nestlet workspace status');
  const endpoint = value.endpoint;
  checkEndpoint(endpoint, state === 'running');
  const primaryFailure = failure(value.primaryFailure);
  const cleanupFailure = failure(value.cleanupFailure);
  return {
    state,
    ...(endpoint ? { endpoint: { host: '127.0.0.1' as const, port: endpoint.port } } : {}),
    ...(primaryFailure ? { primaryFailure } : {}),
    ...(cleanupFailure ? { cleanupFailure } : {}),
  };
}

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

function unary<I extends DescMessage, O extends DescMessage>(
  rpc: ReturnType<typeof createRpc>,
  method: DescMethodUnary<I, O>,
  init: MessageInitShape<I>,
  options: { signal: AbortSignal; timeout?: number | undefined },
): Promise<MessageShape<O>> {
  return rpc(
    `/${method.parent.typeName}/${method.name}`,
    {
      encode: (value: MessageShape<I>) => Buffer.from(toBinary(method.input, value)),
      decode: (bytes) => fromBinary(method.output, bytes),
    },
    create(method.input, init),
    options,
  );
}

export function channel(socketPath: string): HostConnection {
  const client = new Client(`unix:${socketPath}`, credentials.createInsecure());
  const rpc = createRpc(client);
  const method = WorkspacesService.method;
  return {
    socketPath,
    machines: machinesApi(rpc, createStreams(client)),
    async start(id, options, signal) {
      const init = {
        workspaceId: id,
        imageId: options.imageId,
        argv: [...options.argv],
        env: { ...options.env },
        guestTcpPort: options.guestTcpPort,
      };
      return status(await unary(rpc, method.createWorkspace, init, { signal }), id);
    },
    async inspect(id, signal) {
      const timeout = id === probeId ? 250 : undefined;
      return status(
        await unary(rpc, method.getWorkspace, { workspaceId: id }, { signal, timeout }),
        id,
      );
    },
    async renew(id, signal) {
      const result = await unary(rpc, method.renewWorkspace, { workspaceId: id }, { signal });
      if (result.leaseRemainingMs < 1) throw new Error('Invalid Nestlet renewal');
      return result.leaseRemainingMs;
    },
    async release(id, signal) {
      return status(await unary(rpc, method.releaseWorkspace, { workspaceId: id }, { signal }), id);
    },
    async close() {
      client.close();
    },
  };
}
