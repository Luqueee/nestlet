import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Client, credentials, type ClientUnaryCall, type ServiceError } from '@grpc/grpc-js';
import { HostRpcError, type HostConnection } from './connection.js';
import type { MacosWorkspaceOptions, WorkspaceOptions, WorkspaceStatus } from '../model.js';
import {
  StartMacosRequestSchema,
  StartRequestSchema,
  WorkspaceRefSchema,
  WorkspaceStatusSchema,
  RenewResponseSchema,
  Workspaces,
  type WorkspaceRef,
  type WorkspaceStatus as WireStatus,
} from '../generated/workspaces_pb.js';

export const probeId = '00000000-0000-4000-8000-000000000000';

function failure(value: WireStatus['primaryFailure']): string | undefined {
  if (!value) return undefined;
  const kind = value.kind - 0;
  if (kind < 1 || kind > 7) throw new Error('Invalid Nestlet failure');
  return `Nestlet failure kind ${value.kind}`;
}

const rpcPath = (name: string) => `/${Workspaces.typeName}/${name}`;
const ref = (id: string) => create(WorkspaceRefSchema, { workspaceId: id });
const encodeRef = (value: WorkspaceRef) => Buffer.from(toBinary(WorkspaceRefSchema, value));
const decodeStatus = (value: Buffer) => fromBinary(WorkspaceStatusSchema, value);

function checkEndpoint(endpoint: WireStatus['endpoint'], running: boolean): void {
  if (
    running
      ? endpoint && (endpoint.host !== '127.0.0.1' || endpoint.port < 1 || endpoint.port > 65535)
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
            else if (error) reject(new HostRpcError(error.code));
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

async function start(
  rpc: ReturnType<typeof createRpc>,
  id: string,
  options: WorkspaceOptions,
  signal: AbortSignal,
): Promise<WorkspaceStatus> {
  const request = create(StartRequestSchema, {
    workspaceId: id,
    imageId: options.imageId,
    argv: [...options.argv],
    env: { ...options.env },
    guestTcpPort: options.guestTcpPort,
  });
  return status(
    await rpc(
      rpcPath(Workspaces.method.start.name),
      {
        encode: (value) => Buffer.from(toBinary(StartRequestSchema, value)),
        decode: decodeStatus,
      },
      request,
      { signal },
    ),
    id,
  );
}

async function startMacos(
  rpc: ReturnType<typeof createRpc>,
  id: string,
  options: MacosWorkspaceOptions,
  signal: AbortSignal,
): Promise<WorkspaceStatus> {
  const request = create(StartMacosRequestSchema, {
    workspaceId: id,
    bundleId: options.bundleId,
    argv: [...options.argv],
    env: { ...options.env },
  });
  return status(
    await rpc(
      rpcPath(Workspaces.method.startMacos.name),
      {
        encode: (value) => Buffer.from(toBinary(StartMacosRequestSchema, value)),
        decode: decodeStatus,
      },
      request,
      { signal },
    ),
    id,
  );
}

export function channel(socketPath: string): HostConnection {
  const client = new Client(`unix:${socketPath}`, credentials.createInsecure());
  const rpc = createRpc(client);
  async function get(name: string, id: string, signal: AbortSignal, timeout?: number) {
    return status(
      await rpc(rpcPath(name), { encode: encodeRef, decode: decodeStatus }, ref(id), {
        signal,
        timeout,
      }),
      id,
    );
  }
  return {
    socketPath,
    start: (id, options, signal) => start(rpc, id, options, signal),
    startMacos: (id, options, signal) => startMacos(rpc, id, options, signal),
    inspect: (id, signal) =>
      get(Workspaces.method.inspect.name, id, signal, id === probeId ? 250 : undefined),
    async renew(id, signal) {
      const result = await rpc(
        rpcPath(Workspaces.method.renew.name),
        { encode: encodeRef, decode: (value) => fromBinary(RenewResponseSchema, value) },
        ref(id),
        { signal },
      );
      if (result.leaseRemainingMs < 1) throw new Error('Invalid Nestlet renewal');
      return result.leaseRemainingMs;
    },
    release: (id, signal) => get(Workspaces.method.release.name, id, signal),
    async close() {
      client.close();
    },
  };
}
