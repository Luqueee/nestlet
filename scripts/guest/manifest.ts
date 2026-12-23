// The pinned guest asset manifest, crates/nestlet-runtime/guest-assets.json: what `nestlet daemon install` verifies.
import { root } from '../lib/root';
import { sha256File } from '../lib/hash';

export const manifestPath = `${root}/crates/nestlet-runtime/guest-assets.json`;
// Same names and order as `install::GUEST_FILES` in nestlet-runtime.
export const guestFiles = ['kernel', 'initramfs.cpio.gz', 'boot.qcow2', 'blank.qcow2'] as const;

export interface Manifest {
  version: string;
  base_url: string;
  files: { name: string; size: number; sha256: string }[];
}

// Throws on anything `nestlet daemon install` would refuse; `text` is the file's contents.
export function parseManifest(text: string): Manifest {
  const m = JSON.parse(text) as Manifest;
  const keys = (o: object) => Object.keys(o).sort().join();
  if (keys(m) !== 'base_url,files,version') throw new Error('guest-assets.json: unexpected keys');
  if (!/^\d+\.\d+\.\d+(-dev\.\d+)?$/.test(m.version)) throw new Error('guest-assets.json: bad version');
  if (!m.base_url.endsWith('/') || !m.base_url.includes('{version}'))
    throw new Error('guest-assets.json: base_url must contain {version} and end in `/`');
  if (m.files.map((f) => f.name).join() !== guestFiles.join())
    throw new Error(`guest-assets.json must list exactly ${guestFiles.join(', ')}`);
  for (const f of m.files) {
    if (keys(f) !== 'name,sha256,size') throw new Error(`guest-assets.json: ${f.name}: unexpected keys`);
    if (!Number.isSafeInteger(f.size) || f.size <= 0)
      throw new Error(`guest-assets.json: ${f.name}: size must be a positive integer`);
    if (!/^[0-9a-f]{64}$/.test(f.sha256) || /^0+$/.test(f.sha256))
      throw new Error(`guest-assets.json: ${f.name}: sha256 must be a real lowercase digest`);
  }
  return m;
}

export const readManifest = async () => parseManifest(await Bun.file(manifestPath).text());

// Size and digest of the four files of `dir`, in manifest order.
export async function measure(dir: string): Promise<Manifest['files']> {
  return Promise.all(
    guestFiles.map(async (name) => ({
      name,
      size: Bun.file(`${dir}/${name}`).size,
      sha256: await sha256File(`${dir}/${name}`),
    })),
  );
}

// The file text, one file per line like the checked-in one.
export function renderManifest(m: Manifest): string {
  const files = m.files
    .map((f) => `    { "name": "${f.name}", "size": ${f.size}, "sha256": "${f.sha256}" }`)
    .join(',\n');
  return `{\n  "version": "${m.version}",\n  "base_url": "${m.base_url}",\n  "files": [\n${files}\n  ]\n}\n`;
}
