import type {
  DescMessage,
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
