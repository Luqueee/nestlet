import type { MessageInitShape, MessageShape } from '@bufbuild/protobuf';
import {
  Machines,
  type ImageChunkSchema,
  type ImageDetail as WireDetail,
  type Image as WireImage,
} from '../generated/machines_pb.js';
import type { Image, ImageDetail, PruneReport, RemoveReport } from '../image-model.js';
import type { MachinesApi } from './connection.js';
import { shortMs, type Call } from './call.js';
import type { Streams } from './streams.js';

// Moving an archive of up to the host's limit; the host bounds the work itself.
const transferMs = 1_800_000;
const mutateMs = 120_000;
// The host's own deadline is 30 minutes; this only keeps the call from hanging.
const pullMs = 2_100_000;

export function image(value: WireImage): Image {
  if (!value.hostId || !/^sha256:[0-9a-f]{64}$/.test(value.digest))
    throw new Error('Invalid Nestlet image');
  return Object.freeze({
    kind: 'image',
    hostId: value.hostId,
    digest: value.digest,
    tags: Object.freeze([...value.tags]),
    sizeBytes: value.sizeBytes,
    createdAt: value.createdUnixMs ? new Date(Number(value.createdUnixMs)) : undefined,
    os: value.os,
    architecture: value.architecture,
  });
}

function detail(value: WireDetail): ImageDetail {
  if (!value.image) throw new Error('Invalid Nestlet image detail');
  let config: unknown;
  try {
    config = JSON.parse(value.configJson);
  } catch {
    throw new Error('Invalid Nestlet image config');
  }
  return {
    image: image(value.image),
    layers: Object.freeze(
      value.layers.map(({ digest, sizeBytes, mediaType }) =>
        Object.freeze({ digest, sizeBytes, mediaType }),
      ),
    ),
    config,
  };
}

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
      return image(await streams.upload(method.loadImage, parts(tag, chunks), signal, transferMs));
    },
    saveImage: (ref, signal) =>
      archiveData(streams.download(method.saveImage, ref, signal, transferMs)),
    async pullImage(reference, platform, signal) {
      return image(await call(method.pullImage, { reference, platform }, signal, pullMs));
    },
    async listImages(signal) {
      const reply = await call(method.listImages, {}, signal, shortMs);
      return Object.freeze(reply.images.map(image));
    },
    async inspectImage(ref, signal) {
      return detail(await call(method.inspectImage, ref, signal, shortMs));
    },
    async tagImage(ref, tag, signal) {
      return image(await call(method.tagImage, { image: ref, tag }, signal, mutateMs));
    },
    async removeImage(ref, signal): Promise<RemoveReport> {
      const reply = await call(method.removeImage, ref, signal, mutateMs);
      if (!reply.image) throw new Error('Invalid Nestlet image removal');
      return { image: image(reply.image), contentDeleted: reply.contentDeleted };
    },
    async pruneImages(signal): Promise<PruneReport> {
      const reply = await call(method.pruneImages, {}, signal, mutateMs);
      return {
        removedDigests: Object.freeze([...reply.removedDigests]),
        reclaimedBytes: reply.reclaimedBytes,
      };
    },
  };
}
