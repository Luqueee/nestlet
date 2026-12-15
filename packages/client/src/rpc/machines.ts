import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import type {
  DescMessage,
  DescMethodUnary,
  MessageInitShape,
  MessageShape,
} from '@bufbuild/protobuf';
import { Machines } from '../generated/machines_pb';
import { toHostCapabilities as capabilities } from '../facade/capabilities_wire';
import type { MachinesApi } from './connection';
import { shortMs } from './call';
import { buildApi } from './build';
import { fileApi } from './files';
import { imageApi } from './images';
import type { Streams } from './streams';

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
  const { method } = Machines;
  const call = <I extends DescMessage, O extends DescMessage>(
    m: DescMethodUnary<I, O>,
    request: MessageInitShape<I>,
    signal: AbortSignal,
    timeout: number,
  ) => unary(rpc, m, request, { signal, timeout });
  return {
    call,
    negotiate: async (signal) => capabilities(await call(method.negotiate, {}, signal, shortMs)),
    ...imageApi(call, streams),
    ...fileApi(streams),
    ...buildApi(streams),
  };
}
