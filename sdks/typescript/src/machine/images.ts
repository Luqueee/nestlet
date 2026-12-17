import { lstat } from 'node:fs/promises';
import type { HostCapabilities } from '../facade/capabilities';
import type { Image, ImageDetail, PruneReport, RemoveReport } from '../facade/image';
import { toImage, toImageDetail, toPruneReport, toRemoveReport } from '../facade/image_wire';
import type { ImageOptions, LoadImageOptions, PullImageOptions } from '../facade/machines';
import { MachinesService } from '../generated/machines_pb';
import { MachineConfigError, MachineError, mapped, resourceExhausted } from './errors';
import { imageTarget, nonEmpty, optionalString } from './references';
import { archiveData, regularFile, writeNew } from './transfer';
import type { Transport } from './transport';

type Gate = (operation: string, capability: keyof HostCapabilities) => Promise<HostCapabilities>;

interface Context {
  readonly t: Transport;
  readonly gate: Gate;
}

type Machines = Awaited<ReturnType<Transport['machines']>>;

const signalOf = (t: Transport, options: ImageOptions) =>
  options.signal ? AbortSignal.any([t.signal, options.signal]) : t.signal;

async function* framed<T>(header: T, chunks: AsyncIterable<Uint8Array>) {
  yield { part: { case: 'header' as const, value: header } };
  for await (const data of chunks) yield { part: { case: 'data' as const, value: data } };
}

/** A gated unary call: the request is built first, the capability is checked, then it is sent. */
async function gated<T>(
  { t, gate }: Context,
  operation: string,
  send: (machines: Machines) => Promise<T>,
): Promise<T> {
  await gate(operation, 'images');
  return mapped(operation, async () => send(await t.machines()));
}

async function loadImage(
  { t, gate }: Context,
  path: string,
  options: LoadImageOptions,
): Promise<Image> {
  const tag = options.tag === undefined ? '' : nonEmpty('tag', options.tag);
  const { handle, size } = await regularFile(path);
  try {
    const capabilities = await gate('loadImage', 'images');
    if (size > capabilities.maxArchiveBytes) throw new MachineError('loadImage', resourceExhausted);
    const chunks = handle.createReadStream({ highWaterMark: 1 << 20, autoClose: false });
    const signal = signalOf(t, options);
    return await mapped('loadImage', async () =>
      toImage(
        await (
          await t.machines()
        ).upload(MachinesService.method.loadImage, framed({ tag }, chunks), signal, 1800000),
      ),
    );
  } finally {
    await handle.close();
  }
}

async function saveImage(
  { t, gate }: Context,
  image: Image | string,
  path: string,
  options: ImageOptions,
): Promise<void> {
  const pathValue = nonEmpty('path', path);
  if (
    await lstat(pathValue).then(
      () => true,
      () => false,
    )
  )
    throw new MachineConfigError('path', 'already exists');
  const { hostId, reference } = imageTarget('image', image);
  await gate('saveImage', 'images');
  const signal = signalOf(t, options);
  const request = { hostId, reference };
  await mapped('saveImage', async () =>
    writeNew(
      pathValue,
      archiveData(
        (await t.machines()).download(MachinesService.method.saveImage, request, signal, 1800000),
      ),
    ),
  );
}

async function listImages(context: Context): Promise<readonly Image[]> {
  return gated(context, 'listImages', async (machines) => {
    const items: Image[] = [];
    const seen = new Set<string>();
    for (let pageToken = ''; ;) {
      const reply = await machines.call(
        MachinesService.method.listImages,
        { pageToken },
        context.t.signal,
        5000,
      );
      items.push(...reply.images.map((value) => toImage(value)));
      pageToken = reply.nextPageToken;
      if (pageToken === '') return Object.freeze(items);
      if (seen.has(pageToken)) throw new Error('Invalid Nestlet page token');
      seen.add(pageToken);
    }
  });
}

const hasControl = (text: string) =>
  text.split('').some((c) => c.charCodeAt(0) < 0x20 || c === '\x7f');

async function pullImage(
  { t, gate }: Context,
  reference: string,
  options: PullImageOptions,
): Promise<Image> {
  if (
    typeof reference !== 'string' ||
    reference.length > 255 ||
    !reference ||
    hasControl(reference)
  )
    throw new MachineConfigError(
      'reference',
      'must be 1-255 characters without control characters',
    );
  const signal = signalOf(t, options);
  const request = { reference, platform: optionalString('platform', options.platform) };
  await gate('pullImage', 'imagePull');
  return mapped('pullImage', async () =>
    toImage(
      await (await t.machines()).call(MachinesService.method.pullImage, request, signal, 2100000),
    ),
  );
}

function archiveOperations(context: Context) {
  return {
    /** Streams the OCI layout tar at `path` into the host's catalog, where it is verified. Needs `negotiate().images`; not retried after a lost connection. */
    async loadImage(path: string, options: LoadImageOptions = {}): Promise<Image> {
      return loadImage(context, path, options);
    },
    /** Writes the image as an OCI layout tar to a new file at `path`, atomically. An existing path is never overwritten and a failed save leaves no file. */
    async saveImage(
      image: Image | string,
      path: string,
      options: ImageOptions = {},
    ): Promise<void> {
      return saveImage(context, image, path, options);
    },
    /**
     * Download an image from a registry the host's policy names, verify every digest and add
     * it to the catalog under its reference as a tag (none for a reference by digest).
     */
    async pullImage(reference: string, options: PullImageOptions = {}): Promise<Image> {
      return pullImage(context, reference, options);
    },
  };
}

function catalogOperations(context: Context) {
  const { t } = context;
  return {
    /** Lists the images in the host's catalog. */
    async listImages(): Promise<readonly Image[]> {
      return listImages(context);
    },
    /** Returns an image with its layers and config. */
    async inspectImage(image: Image | string): Promise<ImageDetail> {
      const request = imageTarget('image', image);
      return gated(context, 'inspectImage', async (m) =>
        toImageDetail(await m.call(MachinesService.method.inspectImage, request, t.signal, 5000)),
      );
    },
    /** Points a tag at the image; a moved tag leaves the old content in place. */
    async tagImage(image: Image | string, tag: string): Promise<Image> {
      const request = { image: imageTarget('image', image), tag: nonEmpty('tag', tag) };
      return gated(context, 'tagImage', async (m) =>
        toImage(await m.call(MachinesService.method.tagImage, request, t.signal, 120000)),
      );
    },
    /**
     * A tag reference only removes that tag. A digest reference deletes the content and every tag
     * on it, unless a machine uses it: FAILED_PRECONDITION "image in use: <reference>".
     */
    async removeImage(image: Image | string): Promise<RemoveReport> {
      const request = imageTarget('image', image);
      return gated(context, 'removeImage', async (m) =>
        toRemoveReport(await m.call(MachinesService.method.removeImage, request, t.signal, 120000)),
      );
    },
    /** Deletes untagged, unused images and reports what was freed. */
    async pruneImages(): Promise<PruneReport> {
      return gated(context, 'pruneImages', async (m) =>
        toPruneReport(await m.call(MachinesService.method.pruneImages, {}, t.signal, 120000)),
      );
    },
  };
}

/** The images of the host's catalog: archives in and out, lookup, tags, removal and pulls. */
export function imageOperations(t: Transport, gate: Gate) {
  const context = { t, gate };
  return { ...archiveOperations(context), ...catalogOperations(context) };
}
