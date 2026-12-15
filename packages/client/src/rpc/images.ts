import type { MessageInitShape, MessageShape } from '@bufbuild/protobuf';
import { Machines, type ImageChunkSchema } from '../generated/machines_pb';
import { toImage, toImageDetail, toPruneReport, toRemoveReport } from '../facade/machines_wire';
import type { MachinesApi } from './connection';
import { shortMs, type Call } from './call';
import type { Streams } from './streams';

// Moving an archive of up to the host's limit; the host bounds the work itself.
const transferMs = 1_800_000;
const mutateMs = 120_000;
// The host's own deadline is 30 minutes; this only keeps the call from hanging.
const pullMs = 2_100_000;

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
): Pick<
  MachinesApi,
  | 'loadImage'
  | 'saveImage'
  | 'pullImage'
  | 'listImages'
  | 'inspectImage'
  | 'tagImage'
  | 'removeImage'
  | 'pruneImages'
> {
  const { method } = Machines;
  return {
    async loadImage(chunks, tag, signal) {
      return toImage(
        await streams.upload(method.loadImage, parts(tag, chunks), signal, transferMs),
      );
    },
    saveImage: (ref, signal) =>
      archiveData(streams.download(method.saveImage, ref, signal, transferMs)),
    async pullImage(reference, platform, signal) {
      return toImage(await call(method.pullImage, { reference, platform }, signal, pullMs));
    },
    async listImages(signal) {
      const reply = await call(method.listImages, {}, signal, shortMs);
      return Object.freeze(reply.images.map(toImage));
    },
    async inspectImage(ref, signal) {
      return toImageDetail(await call(method.inspectImage, ref, signal, shortMs));
    },
    async tagImage(ref, tag, signal) {
      return toImage(await call(method.tagImage, { image: ref, tag }, signal, mutateMs));
    },
    async removeImage(ref, signal) {
      return toRemoveReport(await call(method.removeImage, ref, signal, mutateMs));
    },
    async pruneImages(signal) {
      return toPruneReport(await call(method.pruneImages, {}, signal, mutateMs));
    },
  };
}
