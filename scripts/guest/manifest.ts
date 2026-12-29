// The pinned guest asset manifest, crates/nestlet-runtime/guest-assets.json: what `nestlet daemon install` verifies.
import { root } from '../lib/root';
import { sha256File, sparseSha256File } from '../lib/hash';

export const manifestPath = `${root}/crates/nestlet-runtime/guest-assets.json`;
// Same names and order as nestlet-runtime expects: `files` is the x86-64 guest, `aarch64_files` the one of a macOS host.
export const guestFiles = {
  files: ['kernel', 'initramfs.cpio.gz', 'boot.qcow2', 'blank.qcow2', 'qboot.rom'],
  aarch64_files: ['kernel', 'initramfs.cpio.gz', 'boot.raw', 'blank.raw'],
};
export type GuestKey = keyof typeof guestFiles;
const guestKeys = Object.keys(guestFiles) as GuestKey[];

type Asset = { name: string; size: number; sha256: string };
export interface Manifest extends Record<GuestKey, Asset[]> {
  version: string;
  base_url: string;
}

// Throws on anything `nestlet daemon install` would refuse; `text` is the file's contents.
export function parseManifest(text: string): Manifest {
  const m = JSON.parse(text) as Manifest;
  const keys = (o: object) => Object.keys(o).sort().join();
  if (keys(m) !== 'aarch64_files,base_url,files,version') throw new Error('guest-assets.json: unexpected keys');
  if (!/^\d+\.\d+\.\d+(-dev\.\d+)?$/.test(m.version)) throw new Error('guest-assets.json: bad version');
  if (!m.base_url.endsWith('/') || !m.base_url.includes('{version}'))
    throw new Error('guest-assets.json: base_url must contain {version} and end in `/`');
  for (const key of guestKeys)
    if (m[key].map((f) => f.name).join() !== guestFiles[key].join())
      throw new Error(`guest-assets.json: ${key} must list exactly ${guestFiles[key].join(', ')}`);
  for (const f of guestKeys.flatMap((key) => m[key])) {
    if (keys(f) !== 'name,sha256,size') throw new Error(`guest-assets.json: ${f.name}: unexpected keys`);
    if (!Number.isSafeInteger(f.size) || f.size <= 0)
      throw new Error(`guest-assets.json: ${f.name}: size must be a positive integer`);
    if (!/^[0-9a-f]{64}$/.test(f.sha256) || /^0+$/.test(f.sha256))
      throw new Error(`guest-assets.json: ${f.name}: sha256 must be a real lowercase digest`);
  }
  return m;
}

export const readManifest = async () => parseManifest(await Bun.file(manifestPath).text());

export const assetDigest = (path: string) => (path.endsWith('.raw') ? sparseSha256File(path) : sha256File(path));

// Size and digest of the guest files of `dir`, in manifest order.
export async function measure(dir: string, key: GuestKey): Promise<Asset[]> {
  return Promise.all(
    guestFiles[key].map(async (name) => ({
      name,
      size: Bun.file(`${dir}/${name}`).size,
      sha256: await assetDigest(`${dir}/${name}`),
    })),
  );
}

// The file text, one file per line like the checked-in one.
export function renderManifest(m: Manifest): string {
  const lists = guestKeys.map((key) => {
    const files = m[key].map((f) => `    { "name": "${f.name}", "size": ${f.size}, "sha256": "${f.sha256}" }`);
    return `  "${key}": [\n${files.join(',\n')}\n  ]`;
  });
  return `{\n  "version": "${m.version}",\n  "base_url": "${m.base_url}",\n${lists.join(',\n')}\n}\n`;
}
