import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { mkdtempSync } from 'node:fs';
import { create } from '@bufbuild/protobuf';
import { Machines } from '../dist/generated/machines_pb.js';
import { fakeHost, mib } from './machines-host.mjs';
import { definition } from './machines-images-host.mjs';

// Test files run in parallel and share the temporary directory; keep this process's own.
process.env.TMPDIR = mkdtempSync(join(tmpdir(), 'nestlet-private-'));

/** @import { ServerReadableStream } from '@grpc/grpc-js' */
/** @import { MessageShape } from '@bufbuild/protobuf' */

const { method } = Machines;
export const hostId = 'host-1';
export const digest = `sha256:${'ab'.repeat(32)}`;
export const maxContextBytes = 4 * 1024 * 1024;

/**
 * @typedef {{ tag: string, dockerfile: string, network: string, noCache: boolean, timeoutMs: number }} Header
 * @typedef {{ header: Header | undefined, headerFirst: boolean, sizes: number[], tar: Buffer, completed: boolean, cancelled: boolean }} Build
 * @typedef {{ onChunk?: (count: number) => void, outcome?: (build: Build) => { code: number, message: string } | undefined }} Hooks
 */

/** @param {Build} build @param {Buffer[]} data @param {Hooks} hooks @param {(error: object | null, reply?: MessageShape<typeof method.buildImage.output>) => void} callback */
function answer(build, data, hooks, callback) {
  build.tar = Buffer.concat(data);
  const failure = hooks.outcome?.(build);
  if (failure) return callback({ code: failure.code, details: failure.message });
  build.completed = true;
  callback(
    null,
    create(method.buildImage.output, {
      image: {
        hostId,
        digest,
        tags: [build.header?.tag ?? ''],
        sizeBytes: 12_345n,
        createdUnixMs: 1_700_000_000_000n,
        os: 'linux',
        architecture: 'amd64',
      },
      network: build.header?.network || 'none',
      cachedSteps: 1,
      totalSteps: 3,
    }),
  );
}

/** @param {Build} build @param {Buffer[]} data @param {Hooks} hooks @param {MessageShape<typeof method.buildImage.input>['part']} part */
function receive(build, data, hooks, part) {
  if (part.case === 'header') {
    build.headerFirst = build.sizes.length === 0 && build.header === undefined;
    const { tag, dockerfile, network, noCache, timeoutMs } = part.value;
    build.header = { tag, dockerfile, network, noCache, timeoutMs };
  } else if (part.case === 'data') {
    build.sizes.push(part.value.length);
    data.push(Buffer.from(part.value));
    hooks.onChunk?.(build.sizes.length);
  }
}

/**
 * The BuildImage service, as extra methods for `fakeHost`. `hooks.onChunk(count)` runs as each data
 * chunk arrives; `hooks.outcome(build)` answers with a failure instead of the built image.
 * @param {Hooks} [hooks]
 */
export function buildStore(hooks = {}) {
  /** @type {Build[]} */
  const builds = [];
  /**
   * @param {ServerReadableStream<MessageShape<typeof method.buildImage.input>, never>} call
   * @param {(error: object | null, reply?: MessageShape<typeof method.buildImage.output>) => void} callback
   */
  const buildImage = (call, callback) => {
    /** @type {Build} */
    const build = {
      header: undefined,
      headerFirst: false,
      sizes: [],
      tar: Buffer.alloc(0),
      completed: false,
      cancelled: false,
    };
    builds.push(build);
    /** @type {Buffer[]} */
    const data = [];
    call.on('cancelled', () => (build.cancelled = true));
    call.on('data', (/** @type {MessageShape<typeof method.buildImage.input>} */ message) =>
      receive(build, data, hooks, message.part),
    );
    call.on('end', () =>
      setTimeout(() => {
        if (!build.cancelled && !call.cancelled) answer(build, data, hooks, callback);
      }, 20),
    );
  };
  return {
    builds,
    extra: {
      definitions: { BuildImage: definition(method.buildImage, true, false) },
      implementations: { BuildImage: buildImage },
    },
  };
}

/**
 * A fake host with build support (network `egress`) unless `negotiated` says otherwise.
 * @param {Hooks} [hooks]
 * @param {Record<string, unknown>} [negotiated]
 * @param {Partial<import('./machines-host.mjs').Handlers>} [handlers]
 */
export async function buildHost(hooks, negotiated = {}, handlers = {}) {
  const store = buildStore(hooks);
  const host = await fakeHost(
    {
      negotiate: () => ({
        systemDisks: true,
        images: true,
        hostId,
        maxArchiveBytes: 100n * mib,
        build: true,
        buildNetworks: ['egress'],
        maxContextBytes: BigInt(maxContextBytes),
        ...negotiated,
      }),
      ...handlers,
    },
    store.extra,
  );
  return { ...host, builds: store.builds };
}
