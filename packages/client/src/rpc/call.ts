import type {
  DescMessage,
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
