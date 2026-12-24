import { open } from 'node:fs/promises';

// SHA-256 of a file, streamed (bundle disks are tens of GiB).
export async function sha256File(path: string): Promise<string> {
  const hasher = new Bun.CryptoHasher('sha256');
  for await (const chunk of Bun.file(path).stream()) hasher.update(chunk);
  return hasher.digest('hex');
}

// The digest guest-assets.json has for a raw disk: SHA-256 over each 64 KiB block with a non-zero byte, preceded
// by its index as a little-endian u64. Hashing 16 GiB of zeros at every start of the host would be too slow.
export async function sparseSha256File(path: string): Promise<string> {
  const block = 64 * 1024;
  const zeros = Buffer.alloc(block);
  const index = Buffer.alloc(8);
  const buffer = Buffer.allocUnsafe(64 * block);
  const hasher = new Bun.CryptoHasher('sha256');
  const file = await open(path);
  try {
    for (let i = 0, filled = buffer.length; filled === buffer.length;) {
      filled = 0;
      for (let n = -1; n !== 0 && filled < buffer.length; filled += n)
        n = (await file.read(buffer, filled, buffer.length - filled, null)).bytesRead;
      for (let at = 0; at < filled; at += block, i++) {
        const bytes = buffer.subarray(at, Math.min(at + block, filled));
        if (bytes.equals(zeros.subarray(0, bytes.length))) continue;
        index.writeBigUInt64LE(BigInt(i));
        hasher.update(index).update(bytes);
      }
    }
  } finally {
    await file.close();
  }
  return hasher.digest('hex');
}
