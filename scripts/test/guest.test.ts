// guest-assets.json is what `nestlet daemon install` verifies: it must be well formed and pin real files.
import { expect, test } from 'bun:test';
import { open, rm } from 'node:fs/promises';
import { guestFiles, parseManifest, readManifest, renderManifest } from '../guest/manifest';
import { mkdtemp } from '../lib/fs';
import { sparseSha256File } from '../lib/hash';
import { root } from '../lib/root';

const entries = (names: string[]) => names.map((name) => ({ name, size: 1, sha256: 'ab'.repeat(32) }));

const good = () => ({
  version: '0.1.0',
  base_url: 'https://example.test/v{version}/',
  files: entries(guestFiles.files),
  aarch64_files: entries(guestFiles.aarch64_files),
});
const bad = (edit: (m: ReturnType<typeof good>) => void) => {
  const m = good();
  edit(m);
  return () => parseManifest(JSON.stringify(m));
};

test('the checked-in manifest is valid, for the crate version and not a placeholder', async () => {
  const m = await readManifest();
  const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
  expect(crate).toContain(`version = "${m.version}"`);
});

test('malformed manifests are refused', () => {
  expect(parseManifest(JSON.stringify(good()))).toEqual(good());
  expect(bad((m) => m.files.pop())).toThrow('files must list exactly');
  expect(bad((m) => m.aarch64_files.reverse())).toThrow('aarch64_files must list exactly');
  expect(bad((m) => (m.aarch64_files[3].name = 'blank.qcow2'))).toThrow('aarch64_files must list exactly');
  expect(bad((m) => (m.aarch64_files[3].sha256 = '0'.repeat(64)))).toThrow('blank.raw: sha256 must be a real lowercase digest');
  expect(bad((m) => (m.aarch64_files[2].size = 0))).toThrow('boot.raw: size must be a positive integer');
  expect(bad((m) => delete (m as Record<string, unknown>).aarch64_files)).toThrow('unexpected keys');
  expect(bad((m) => (m.files[0].sha256 = '0'.repeat(64)))).toThrow('real lowercase digest');
  expect(bad((m) => (m.files[1].sha256 = 'AB'.repeat(32)))).toThrow('real lowercase digest');
  expect(bad((m) => (m.files[2].size = 0))).toThrow('positive integer');
  expect(bad((m) => (m.base_url = 'https://example.test/v/'))).toThrow('{version}');
  expect(bad((m) => ((m as Record<string, unknown>).extra = 1))).toThrow('unexpected keys');
});

test('the rendered file parses back', () => {
  expect(parseManifest(renderManifest(good()))).toEqual(good());
});

test('a sparse digest does not depend on where the file has holes', async () => {
  const dir = await mkdtemp();
  try {
    const bytes = Buffer.alloc(200_000);
    bytes[70_000] = 0x01;
    bytes[199_999] = 0xff;
    await Bun.write(`${dir}/written.raw`, bytes);
    const file = await open(`${dir}/holes.raw`, 'w');
    for (const at of [70_000, 199_999]) await file.write(bytes, at, 1, at);
    await file.close();
    // Fixed, because nestlet-runtime computes the same digest in Rust.
    const digest = '7c426ab1e659c5a4cb5b01b7232173e15c9c8e539063164a434332d1158a8e62';
    expect(await sparseSha256File(`${dir}/written.raw`)).toBe(digest);
    expect(await sparseSha256File(`${dir}/holes.raw`)).toBe(digest);
  } finally {
    await rm(dir, { recursive: true });
  }
});

test('a sparse digest counts blocks across the whole file, past one read', async () => {
  const dir = await mkdtemp();
  try {
    const file = await open(`${dir}/large.raw`, 'w');
    await file.write(Buffer.from([1]), 0, 1, 100 * 65_536);
    await file.close();
    const index = Buffer.alloc(8);
    index.writeBigUInt64LE(100n);
    const expected = new Bun.CryptoHasher('sha256').update(index).update(Buffer.from([1])).digest('hex');
    expect(await sparseSha256File(`${dir}/large.raw`)).toBe(expected);
  } finally {
    await rm(dir, { recursive: true });
  }
});
