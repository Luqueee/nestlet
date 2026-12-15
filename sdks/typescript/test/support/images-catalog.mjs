import { createHash } from 'node:crypto';
import { status } from '@grpc/grpc-js';
import { Fail, mib } from './machines-host.mjs';

/** @typedef {{ hostId: string, reference: string }} Ref */

export const hostId = 'host-1';
export const maxArchiveBytes = 4n * mib;
/** An archive the fake host verifies starts with this; the rest is opaque. */
export const magic = 'OCI-LAYOUT!';
export const chunkBytes = 1 << 20;
export const layer = {
  digest: `sha256:${'1'.repeat(64)}`,
  sizeBytes: 3n,
  mediaType: 'application/vnd.oci.image.layer.v1.tar',
};
export const configJson = '{"architecture":"amd64","config":{"Cmd":["/bin/true"]}}';

/** A valid archive of `size` bytes. @param {number} size */
export const archive = (size) =>
  Buffer.concat([Buffer.from(magic), Buffer.alloc(size - magic.length, 7)]);

const digestOf = (/** @type {Buffer} */ bytes) =>
  `sha256:${createHash('sha256').update(bytes).digest('hex')}`;
const isDigest = (/** @type {string} */ reference) => /^sha256:[0-9a-f]{64}$/.test(reference);
/** `name` means `name:latest`; empty for a syntax the host refuses. */
function normalize(/** @type {string} */ tag) {
  if (!/^[^\s:]+(:[^\s:]+)?$/.test(tag)) return '';
  return tag.includes(':') ? tag : `${tag}:latest`;
}

/** The host's catalog rules, with the exact error codes and texts. */
export class Catalog {
  /** @type {Map<string, { bytes: Buffer, tags: Set<string>, inUse: boolean }>} */
  images = new Map();
  /** Every reference a unary or save request asked for. @type {Ref[]} */
  refs = [];
  /** The page token of every list request. @type {string[]} */
  pageTokens = [];

  /** @param {string} digest */
  wire(digest) {
    const found = this.images.get(digest);
    if (!found) throw new Fail(status.NOT_FOUND, 'unknown image');
    return {
      hostId,
      digest,
      tags: Array.from(found.tags).toSorted(),
      sizeBytes: BigInt(found.bytes.length),
      createTime: { seconds: 1_700_000_000n, nanos: 0 },
      os: 'linux',
      architecture: 'amd64',
    };
  }

  /**
   * A page of `size` images (the fakes use 2, so lists walk tokens); the token is the index of the next one, `stuck` makes it the same
   * every time.
   * @param {string} token @param {number} size @param {boolean} [stuck]
   */
  page(token, size, stuck = false) {
    this.pageTokens.push(token);
    const digests = Array.from(this.images.keys());
    const end = (token === '' ? 0 : Number(token)) + size;
    return {
      images: digests.slice(end - size, end).map((digest) => this.wire(digest)),
      nextPageToken: stuck ? 'same' : end < digests.length ? String(end) : '',
    };
  }

  /** @param {Ref} ref */
  resolve(ref) {
    this.refs.push({ hostId: ref.hostId, reference: ref.reference });
    const unknown = new Fail(status.NOT_FOUND, 'unknown image');
    if (ref.hostId !== '' && ref.hostId !== hostId) throw unknown;
    if (isDigest(ref.reference)) {
      if (!this.images.has(ref.reference)) throw unknown;
      return ref.reference;
    }
    const tag = normalize(ref.reference);
    if (!tag) throw new Fail(status.INVALID_ARGUMENT, 'bad reference');
    for (const [digest, found] of this.images) if (found.tags.has(tag)) return digest;
    throw unknown;
  }

  /** Moves the tag, leaving the old content in place. @param {string} digest @param {string} name */
  tag(digest, name) {
    const tag = normalize(name);
    if (!tag) throw new Fail(status.INVALID_ARGUMENT, 'bad tag');
    for (const found of this.images.values()) found.tags.delete(tag);
    this.images.get(digest)?.tags.add(tag);
  }

  /** @param {Buffer} bytes @param {string} [name] */
  seed(bytes, name) {
    const digest = digestOf(bytes);
    this.images.set(digest, this.images.get(digest) ?? { bytes, tags: new Set(), inUse: false });
    if (name) this.tag(digest, name);
    return digest;
  }

  /** @param {string} digest */
  markInUse(digest) {
    const found = this.images.get(digest);
    if (found) found.inUse = true;
  }

  /** @param {Ref} ref */
  remove(ref) {
    const digest = this.resolve(ref);
    const image = this.wire(digest);
    if (!isDigest(ref.reference)) {
      this.images.get(digest)?.tags.delete(normalize(ref.reference));
      return { image, contentDeleted: false };
    }
    if (this.images.get(digest)?.inUse)
      throw new Fail(status.FAILED_PRECONDITION, `image in use: ${ref.reference}`, 'image_in_use', {
        image: ref.reference,
      });
    this.images.delete(digest);
    return { image, contentDeleted: true };
  }

  prune() {
    const removedDigests = [];
    let reclaimedBytes = 0n;
    for (const [digest, found] of Array.from(this.images))
      if (found.tags.size === 0 && !found.inUse) {
        this.images.delete(digest);
        removedDigests.push(digest);
        reclaimedBytes += BigInt(found.bytes.length);
      }
    return { removedDigests, reclaimedBytes };
  }
}
