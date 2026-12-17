import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodUnary,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import type { MachinesApi } from './connection';
import type { Streams } from './call';

export type Rpc = <Request, Response>(
  path: string,
  codec: { encode: (request: Request) => Buffer; decode: (bytes: Buffer) => Response },
  request: Request,
  options: { signal: AbortSignal; timeout?: number | undefined },
) => Promise<Response>;

function unary<I extends DescMessage, O extends DescMessage>(
  rpc: Rpc,
  method: DescMethodUnary<I, O>,
  request: MessageInitShape<I>,
  options: { signal: AbortSignal; timeout: number },
): Promise<MessageShape<O>> {
  return rpc(
    `/${method.parent.typeName}/${method.name}`,
    {
      encode: (value: MessageInitShape<I>) =>
        Buffer.from(toBinary(method.input, create(method.input, value))),
      decode: (bytes) => fromBinary(method.output, bytes),
    },
    request,
    options,
  );
}

export function machinesApi(rpc: Rpc, streams: Streams): MachinesApi {
  const call = <I extends DescMessage, O extends DescMessage>(
    m: DescMethodUnary<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ) => unary(rpc, m, request, { signal, timeout });
  return {
    call,
    upload: (m, requests, signal, timeout) => streams.upload(m, requests, signal, timeout),
    download: (m, request, signal, timeout) => streams.download(m, request, signal, timeout),
    duplex: (m, signal) => streams.duplex(m, signal),
  };
}
