import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodBiDiStreaming,
  DescMethodClientStreaming,
  DescMethodServerStreaming,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import { Metadata } from '@grpc/grpc-js';
import { MachinesService } from '../generated/machines_pb';
import { toSystemDisk } from '../facade/system_disk_wire';
import type { SystemDisk } from '../facade/system_disk';
import type { Duplex, Streams } from './call';
import { HostRpcError, type MachinesApi } from './connection';
import { machinesApi, type Rpc } from './machines';
import { hostRpcError } from './reason';

export interface NativeStatus {
  code: number;
  message: Buffer;
  details: Buffer;
}

export interface NativeCall {
  send(message: Buffer): Promise<void>;
  finish(): Promise<void>;
  receive(): Promise<{ message: Buffer } | { status: NativeStatus }>;
  cancel(): Promise<void>;
}

export interface NativeRuntime {
  start(method: string, mode: 'unary' | 'client' | 'server' | 'bidi'): Promise<NativeCall>;
  importDisk(fd: number, id: string, role: string): Promise<NativeCall>;
  close(): Promise<void>;
}

function failure(status: NativeStatus): HostRpcError {
  const metadata = new Metadata();
  if (status.details.length) metadata.set('grpc-status-details-bin', status.details);
  return hostRpcError({ code: status.code, details: status.message.toString('utf8'), metadata });
}

class Exchange {
  readonly call: Promise<NativeCall>;
  private timedOut = false;
  private timer: NodeJS.Timeout | undefined;
  private readonly signal: AbortSignal;
  private readonly abort = () => {
    void this.call.then((call) => call.cancel()).catch(() => undefined);
  };

  constructor(
    start: () => Promise<NativeCall>,
    { signal, timeout }: { signal: AbortSignal; timeout?: number | undefined },
  ) {
    this.signal = signal;
    signal.throwIfAborted();
    this.call = start();
    void this.call.catch(() => undefined);
    signal.addEventListener('abort', this.abort, { once: true });
    if (signal.aborted) this.abort();
    if (timeout !== undefined && Number.isFinite(timeout)) {
      const started = performance.now();
      const expire = () => {
        const remaining = timeout - (performance.now() - started);
        if (remaining > 0) {
          this.timer = setTimeout(expire, Math.min(remaining, 2_147_483_647));
        } else {
          this.timedOut = true;
          this.abort();
        }
      };
      this.timer = setTimeout(expire, Math.min(Math.max(0, timeout), 2_147_483_647));
    }
  }

  translate(error: unknown): never {
    if (this.signal.aborted) throw this.signal.reason;
    if (this.timedOut) throw new HostRpcError(4, 'Deadline exceeded');
    throw error;
  }

  async receive(): Promise<Buffer | undefined> {
    const result = await (await this.call).receive();
    if (this.signal.aborted) throw this.signal.reason;
    if (this.timedOut) throw new HostRpcError(4, 'Deadline exceeded');
    if ('message' in result) return result.message;
    if (result.status.code !== 0) throw failure(result.status);
    return undefined;
  }

  close(): void {
    clearTimeout(this.timer);
    this.signal.removeEventListener('abort', this.abort);
    this.abort();
  }
}

function encoder<I extends DescMessage>(method: { input: I }, value: MessageInitShape<I>): Buffer {
  return Buffer.from(toBinary(method.input, create(method.input, value)));
}

function decoder<O extends DescMessage>(method: { output: O }, value: Buffer): MessageShape<O> {
  return fromBinary(method.output, value);
}

async function response(exchange: Exchange): Promise<Buffer> {
  const value = await exchange.receive();
  if (value === undefined || (await exchange.receive()) !== undefined)
    throw new Error('Invalid Nestlet RPC response');
  return value;
}

function unary(runtime: NativeRuntime): Rpc {
  return async (path, codec, request, { signal, timeout }) => {
    const exchange = new Exchange(
      () => runtime.start(path.slice(path.lastIndexOf('/') + 1), 'unary'),
      { signal, timeout },
    );
    try {
      const call = await exchange.call;
      await call.send(codec.encode(request));
      await call.finish();
      return codec.decode(await response(exchange));
    } catch (error) {
      return exchange.translate(error);
    } finally {
      exchange.close();
    }
  };
}

function upload(runtime: NativeRuntime): Streams['upload'] {
  return async function uploadRequests<I extends DescMessage, O extends DescMessage>(
    method: DescMethodClientStreaming<I, O>,
    requests: AsyncIterable<MessageInitShape<I>>,
    signal: AbortSignal,
    timeout: number,
  ): Promise<MessageShape<O>> {
    const exchange = new Exchange(() => runtime.start(method.name, 'client'), { signal, timeout });
    try {
      const call = await exchange.call;
      for await (const request of requests) await call.send(encoder(method, request));
      await call.finish();
      return decoder(method, await response(exchange));
    } catch (error) {
      if (
        error instanceof Error &&
        (error.message.includes('call is terminal; receive its status') ||
          error.message.includes('finish failed (ABI result 2)'))
      ) {
        try {
          return decoder(method, await response(exchange));
        } catch (terminal) {
          return exchange.translate(terminal);
        }
      }
      return exchange.translate(error);
    } finally {
      exchange.close();
    }
  };
}

function download(runtime: NativeRuntime): Streams['download'] {
  return async function* downloadResponses<I extends DescMessage, O extends DescMessage>(
    method: DescMethodServerStreaming<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ): AsyncGenerator<MessageShape<O>> {
    const exchange = new Exchange(() => runtime.start(method.name, 'server'), { signal, timeout });
    try {
      const call = await exchange.call;
      await call.send(encoder(method, request));
      await call.finish();
      for (;;) {
        const bytes = await exchange.receive();
        if (bytes === undefined) return;
        yield decoder(method, bytes);
      }
    } catch (error) {
      exchange.translate(error);
    } finally {
      exchange.close();
    }
  };
}

function duplex(runtime: NativeRuntime): Streams['duplex'] {
  return function duplexStream<I extends DescMessage, O extends DescMessage>(
    method: DescMethodBiDiStreaming<I, O>,
    signal: AbortSignal,
  ): Duplex<I, O> {
    const exchange = new Exchange(() => runtime.start(method.name, 'bidi'), { signal });
    let writes = Promise.resolve();
    let writeFailure: unknown;
    return {
      write(request) {
        writes = writes.then(async () => (await exchange.call).send(encoder(method, request)));
        return writes.catch((error: unknown) => exchange.translate(error));
      },
      end() {
        writes = writes.then(async () => (await exchange.call).finish());
        void writes.catch((error: unknown) => {
          writeFailure = error;
          exchange.close();
        });
      },
      cancel: () => exchange.close(),
      responses: (async function* () {
        try {
          for (;;) {
            const bytes = await exchange.receive();
            if (bytes === undefined) return;
            yield decoder(method, bytes);
          }
        } catch (error) {
          exchange.translate(writeFailure ?? error);
        } finally {
          exchange.close();
        }
      })(),
    };
  };
}

function streams(runtime: NativeRuntime): Streams {
  return { upload: upload(runtime), download: download(runtime), duplex: duplex(runtime) };
}

export async function importDisk(
  runtime: NativeRuntime,
  source: { fd: number; id: string; role: string },
  signal: AbortSignal,
): Promise<SystemDisk> {
  const exchange = new Exchange(() => runtime.importDisk(source.fd, source.id, source.role), {
    signal,
  });
  try {
    return toSystemDisk(
      fromBinary(MachinesService.method.getDisk.output, await response(exchange)),
    );
  } catch (error) {
    return exchange.translate(error);
  } finally {
    exchange.close();
  }
}

export function embeddedMachines(runtime: NativeRuntime): MachinesApi {
  return machinesApi(unary(runtime), streams(runtime));
}
