import type { MessageInitShape, MessageShape } from '@bufbuild/protobuf';
import { Machines, type ImageChunkSchema } from '../generated/machines_pb';
import { toImage } from '../facade/image_wire';
import type { MachinesApi } from './connection';
import type { Call } from './call';
import type { Streams } from './streams';

// Moving an archive of up to the host's limit; the host bounds the work itself.
const transferMs = 1_800_000;

async function* parts(
  tag: string,
  chunks: AsyncIterable<Uint8Array>,
): AsyncGenerator<MessageInitShape<typeof ImageChunkSchema>> {
  yield { part: { case: 'header', value: { tag } } };
  for await (const data of chunks) yield { part: { case: 'data', value: data } };
}

async function* archiveData(
  chunks: AsyncIterable<MessageShape<typeof ImageChunkSchema>>,
): AsyncGenerator<Uint8Array> {
  for await (const chunk of chunks) {
    if (chunk.part.case !== 'data') throw new Error('Invalid Nestlet image archive');
    yield chunk.part.value;
  }
}

export function imageApi(
  call: Call,
  streams: Streams,
): Pick<MachinesApi, 'loadImage' | 'saveImage'> {
  const { method } = Machines;
  return {
    async loadImage(chunks, tag, signal) {
      return toImage(
        await streams.upload(method.loadImage, parts(tag, chunks), signal, transferMs),
      );
    },
    saveImage: (ref, signal) =>
      archiveData(streams.download(method.saveImage, ref, signal, transferMs)),
  };
}
