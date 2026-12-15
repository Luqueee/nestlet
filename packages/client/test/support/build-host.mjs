import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { mkdtempSync } from 'node:fs';
import { create } from '@bufbuild/protobuf';
import { Machines } from '../../dist/generated/machines_pb.js';
import { fakeHost, mib, statusOf } from './machines-host.mjs';
import { definition } from './images-host.mjs';

// Test files run in parallel and share the temporary directory; keep this process's own.
process.env.TMPDIR = mkdtempSync(join(tmpdir(), 'nestlet-private-'));

/** @import { ServerReadableStream } from '@grpc/grpc-js' */
/** @import { MessageShape } from '@bufbuild/protobuf' */

const { method } = Machines;
export const hostId = 'host-1';
export const digest = `sha256:${'ab'.repeat(32)}`;
export const maxContextBytes = 4 * 1024 * 1024;

/**
 * @import { BuildEntryKind, BuildHeaderSchema } from '../../dist/generated/build_pb.js'
 * @typedef {{ source: MessageShape<typeof BuildHeaderSchema>['source'], tag: string, network: string, noCache: boolean, timeoutMs: number, ignore: string[] }} Header
 * @typedef {{ path: string, kind: BuildEntryKind, mode: number, size: bigint, linkTarget: string, data: Buffer }} Entry
 * @typedef {{ header: Header | undefined, headerFirst: boolean, sizes: number[], entries: Entry[], completed: boolean, cancelled: boolean }} Build
 * @typedef {{ onChunk?: (count: number) => void, outcome?: (build: Build) => { code: number, message: string } | undefined }} Hooks
 */

/**
 * The plan a fluent build sent, as its base and its steps as plain arrays: `['run', 'shell', text]`,
 * `['run', 'exec', argv]`, `['env', [[name, value]]]`, `['workdir', path]`, `['copy', source, destination]`.
 * @param {Build | undefined} build
 */
export function sentPlan(build) {
  const source = build?.header?.source;
  if (source?.case !== 'plan') throw new Error('the build did not send a plan');
  const steps = source.value.steps.map(({ step }) => {
    switch (step.case) {
      case 'run':
        return step.value.form.case === 'shell'
          ? ['run', 'shell', step.value.form.value]
          : ['run', 'exec', step.value.form.value?.argv];
      case 'env':
        return ['env', step.value.vars.map(({ name, value }) => [name, value])];
      case 'workdir':
        return ['workdir', step.value];
      case 'copy':
        return ['copy', step.value.source, step.value.destination];
      default:
        throw new Error(`unexpected step ${step.case}`);
    }
  });
  return { base: source.value.base, steps };
}

/** @param {Build} build @param {Hooks} hooks @param {(error: object | null, reply?: MessageShape<typeof method.buildImage.output>) => void} callback */
function answer(build, hooks, callback) {
  const failure = hooks.outcome?.(build);
  if (failure) return callback(statusOf(failure));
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

/** @param {Build} build @param {Hooks} hooks @param {MessageShape<typeof method.buildImage.input>['part']} part */
function receive(build, hooks, part) {
  if (part.case === 'header') {
    build.headerFirst =
      build.sizes.length === 0 && build.entries.length === 0 && build.header === undefined;
    const { tag, source, network, noCache, timeoutMs, ignore } = part.value;
    build.header = { tag, source, network, noCache, timeoutMs, ignore: [...ignore] };
  } else if (part.case === 'entry') {
    const { path, kind, mode, size, linkTarget } = part.value;
    build.entries.push({ path, kind, mode, size, linkTarget, data: Buffer.alloc(0) });
  } else if (part.case === 'data') {
    build.sizes.push(part.value.length);
    const last = build.entries.at(-1);
    if (last) last.data = Buffer.concat([last.data, part.value]);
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
      entries: [],
      completed: false,
      cancelled: false,
    };
    builds.push(build);
    call.on('cancelled', () => (build.cancelled = true));
    call.on('data', (/** @type {MessageShape<typeof method.buildImage.input>} */ message) =>
      receive(build, hooks, message.part),
    );
    call.on('end', () =>
      setTimeout(() => {
        if (!build.cancelled && !call.cancelled) answer(build, hooks, callback);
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
