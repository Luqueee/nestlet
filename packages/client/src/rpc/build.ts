import type { MessageInitShape } from '@bufbuild/protobuf';
import { Machines, type BuildChunkSchema } from '../generated/machines_pb';
import type { BuiltImage } from '../model/build';
import type { MachinesApi } from './connection';
import { toImage } from '../facade/machines_wire';
import type { Streams } from './streams';

// The host bounds the build itself (its default is longer than any caller usually asks for);
// this only keeps the call from hanging, and leaves room beyond a requested `timeoutMs`.
const defaultMs = 3_600_000;
const graceMs = 120_000;

async function* parts(
  header: Parameters<MachinesApi['buildImage']>[0],
  chunks: AsyncIterable<Uint8Array>,
): AsyncGenerator<MessageInitShape<typeof BuildChunkSchema>> {
  yield { part: { case: 'header', value: header } };
  for await (const data of chunks) yield { part: { case: 'data', value: data } };
}

export function buildApi(streams: Streams): Pick<MachinesApi, 'buildImage'> {
  return {
    async buildImage(header, chunks, signal) {
      const timeout = (header.timeoutMs || defaultMs) + graceMs;
      const reply = await streams.upload(
        Machines.method.buildImage,
        parts(header, chunks),
        signal,
        timeout,
      );
      if (!reply.image) throw new Error('Invalid Nestlet build result');
      const result: BuiltImage = {
        ...toImage(reply.image),
        network: reply.network,
        cachedSteps: reply.cachedSteps,
        totalSteps: reply.totalSteps,
      };
      return Object.freeze(result);
    },
  };
}
