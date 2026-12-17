import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodBiDiStreaming,
  DescMethodClientStreaming,
  DescMethodServerStreaming,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import { Metadata, type Client } from '@grpc/grpc-js';
import type { HostRpcError } from './connection';
import { hostRpcError } from './reason';
import type { Duplex, Streams } from './call';

function serviceError(error: unknown): HostRpcError | undefined {
  if (typeof error !== 'object' || error === null || !('code' in error)) return undefined;
  if (typeof error.code !== 'number') return undefined;
  return hostRpcError({
    code: error.code,
    ...('details' in error && typeof error.details === 'string' ? { details: error.details } : {}),
    ...('metadata' in error && error.metadata instanceof Metadata
      ? { metadata: error.metadata }
      : {}),
  });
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

const duplex =
  (client: Client): Streams['duplex'] =>
  <I extends DescMessage, O extends DescMessage>(
    method: DescMethodBiDiStreaming<I, O>,
    signal: AbortSignal,
  ): Duplex<I, O> => {
    signal.throwIfAborted();
    const call = client.makeBidiStreamRequest<MessageInitShape<I>, MessageShape<O>>(
      path(method),
      encoder(method),
      decoder(method),
    );
    const abort = () => call.cancel();
    signal.addEventListener('abort', abort, { once: true });
    return {
      async write(request) {
        if (!call.write(request)) await drained(call);
      },
      end: () => call.end(),
      cancel: () => call.cancel(),
      responses: (async function* () {
        try {
          yield* call;
        } catch (error) {
          if (signal.aborted) throw signal.reason;
          throw serviceError(error) ?? error;
        } finally {
          signal.removeEventListener('abort', abort);
          call.cancel();
        }
      })(),
    };
  };

export const createStreams = (client: Client): Streams => ({
  upload: upload(client),
  download: download(client),
  duplex: duplex(client),
});
