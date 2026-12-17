import type {
  DescMessage,
  DescMethodBiDiStreaming,
  DescMethodClientStreaming,
  DescMethodServerStreaming,
  DescMethodUnary,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';

/** One unary machines RPC with its deadline in milliseconds. */
export type Call = <I extends DescMessage, O extends DescMessage>(
  m: DescMethodUnary<I, O>,
  request: MessageInitShape<I>,
  signal: AbortSignal,
  timeout: number,
) => Promise<MessageShape<O>>;

export const shortMs = 5_000;

/** An open bidirectional call. */
export interface Duplex<I extends DescMessage, O extends DescMessage> {
  /** Resolves once the message is written and the stream can take another. */
  write(request: MessageInitShape<I>): Promise<void>;
  /** Half-closes the request side. */
  end(): void;
  /** Cancels the call. */
  cancel(): void;
  /** The replies; ends when the host ends the call, and throws `HostRpcError` when it fails. */
  readonly responses: AsyncIterable<MessageShape<O>>;
}

/** Streaming machines RPCs. Failures reject with `HostRpcError`; an abort rejects with its reason. */
export interface Streams {
  /** Opens a bidirectional call that has no deadline; aborting `signal` cancels it. */
  duplex<I extends DescMessage, O extends DescMessage>(
    method: DescMethodBiDiStreaming<I, O>,
    signal: AbortSignal,
  ): Duplex<I, O>;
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
