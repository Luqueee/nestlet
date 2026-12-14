import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodClientStreaming,
  DescMethodServerStreaming,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import type { Client } from '@grpc/grpc-js';
import { HostRpcError } from './connection.js';

/** Streaming machines RPCs. Failures reject with `HostRpcError`; an abort rejects with its reason. */
export interface Streams {
  /** Sends `requests` with backpressure and resolves with the single reply. */
  upload<I extends DescMessage, O extends DescMessage>(
    method: DescMethodClientStreaming<I, O>,
    requests: AsyncIterable<MessageInitShape<I>>,
    signal: AbortSignal,
    timeout: number,
  ): Promise<MessageShape<O>>;
  /** Cancelling the iteration, or aborting, cancels the call. */
  download<I extends DescMessage, O extends DescMessage>(
    method: DescMethodServerStreaming<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ): AsyncIterable<MessageShape<O>>;
}

function serviceError(error: unknown): HostRpcError | undefined {
  if (typeof error !== 'object' || error === null || !('code' in error)) return undefined;
  if (typeof error.code !== 'number') return undefined;
  const detail = 'details' in error && typeof error.details === 'string' ? error.details : '';
  return new HostRpcError(error.code, detail);
}

const encoder =
  <I extends DescMessage>(method: { input: I }) =>
  (value: MessageInitShape<I>) =>
    Buffer.from(toBinary(method.input, create(method.input, value)));
const decoder =
  <O extends DescMessage>(method: { output: O }) =>
  (bytes: Buffer) =>
    fromBinary(method.output, bytes);
const path = (method: { parent: { typeName: string }; name: string }) =>
  `/${method.parent.typeName}/${method.name}`;

/** Resolves when the stream can take more writes, or is closed. */
const drained = (call: NodeJS.EventEmitter) =>
  new Promise<void>((resolve) => {
    const done = () => {
      call.off('drain', done);
      call.off('close', done);
      resolve();
    };
    call.on('drain', done);
    call.on('close', done);
  });

const upload =
  (client: Client): Streams['upload'] =>
  <I extends DescMessage, O extends DescMessage>(
    method: DescMethodClientStreaming<I, O>,
    requests: AsyncIterable<MessageInitShape<I>>,
    signal: AbortSignal,
    timeout: number,
  ): Promise<MessageShape<O>> => {
    signal.throwIfAborted();
    return new Promise((resolve, reject) => {
      let settled = false;
      let failure: unknown;
      const abort = () => call.cancel();
      const call = client.makeClientStreamRequest<MessageInitShape<I>, MessageShape<O>>(
        path(method),
        encoder(method),
        decoder(method),
        { deadline: Date.now() + timeout },
        (error, response) => {
          settled = true;
          signal.removeEventListener('abort', abort);
          if (signal.aborted) reject(signal.reason);
          else if (failure !== undefined) reject(failure);
          else if (error) reject(serviceError(error) ?? error);
          else if (response === undefined) reject(new Error('Invalid Nestlet RPC response'));
          else resolve(response);
        },
      );
      signal.addEventListener('abort', abort, { once: true });
      void (async () => {
        for await (const request of requests) {
          if (settled) return;
          if (!call.write(request)) await drained(call);
        }
        call.end();
      })().catch((error: unknown) => {
        failure = error;
        call.cancel();
      });
    });
  };

const download = (client: Client): Streams['download'] =>
  async function* <I extends DescMessage, O extends DescMessage>(
    method: DescMethodServerStreaming<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ): AsyncGenerator<MessageShape<O>> {
    signal.throwIfAborted();
    const call = client.makeServerStreamRequest<MessageInitShape<I>, MessageShape<O>>(
      path(method),
      encoder(method),
      decoder(method),
      request,
      { deadline: Date.now() + timeout },
    );
    const abort = () => call.cancel();
    signal.addEventListener('abort', abort, { once: true });
    try {
      yield* call;
    } catch (error) {
      if (signal.aborted) throw signal.reason;
      throw serviceError(error) ?? error;
    } finally {
      signal.removeEventListener('abort', abort);
      call.cancel();
    }
  };

export const createStreams = (client: Client): Streams => ({
  upload: upload(client),
  download: download(client),
});
