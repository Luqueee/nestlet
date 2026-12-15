import { create } from '@bufbuild/protobuf';
import { Machines } from '../dist/generated/machines_pb.js';
import { Fail, fakeHost } from './machines-host.mjs';
import { definition } from './machines-images-host.mjs';

/** @import { MessageShape } from '@bufbuild/protobuf' */

const { method } = Machines;
export const digest = `sha256:${'cd'.repeat(32)}`;

/** @typedef {MessageShape<typeof method.commitMachine.input>} Request */

/**
 * @param {(request: Request) => unknown} onCommit
 * @param {Request[]} commits
 * @param {{ cancelled: number }} state
 */
function commitHandler(onCommit, commits, state) {
  return (/** @type {{ request: Request, on: Function }} */ call, /** @type {Function} */ done) => {
    commits.push(call.request);
    call.on('cancelled', () => (state.cancelled += 1));
    const image = create(method.commitMachine.output, {
      hostId: 'host-1',
      digest,
      tags: [call.request.tag],
      sizeBytes: 7n,
      createdUnixMs: 1_700_000_000_000n,
      os: 'linux',
      architecture: 'amd64',
    });
    Promise.resolve(call.request)
      .then(onCommit)
      .then(
        () => {
          done(null, image);
        },
        (error) => {
          if (!(error instanceof Fail)) throw error;
          done({ code: error.code, details: error.message });
        },
      );
  };
}

/**
 * A fake host with commit support unless `negotiated` says otherwise. `onCommit` may throw a `Fail`
 * or return a promise the call waits for; `state.cancelled` counts calls the client abandoned.
 * @param {(request: Request) => unknown} [onCommit]
 * @param {Record<string, unknown>} [negotiated]
 */
export async function commitHost(onCommit = () => undefined, negotiated = {}) {
  /** @type {Request[]} */
  const commits = [];
  const state = { cancelled: 0 };
  const host = await fakeHost(
    {
      negotiate: () => ({
        systemDisks: true,
        images: true,
        hostId: 'host-1',
        commit: true,
        ...negotiated,
      }),
    },
    {
      definitions: { CommitMachine: definition(method.commitMachine, false, false) },
      implementations: { CommitMachine: commitHandler(onCommit, commits, state) },
    },
  );
  return { ...host, commits, state };
}
