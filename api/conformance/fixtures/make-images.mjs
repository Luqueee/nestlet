// Regenerates images/*.tar, the OCI layout archives the image scenarios load, and prints their
// digests (the scenarios name them). Deterministic: running it again changes no byte.
//   node api/conformance/fixtures/make-images.mjs
import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const out = join(dirname(fileURLToPath(import.meta.url)), 'images');
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

/** A ustar archive of `entries`; `type` is the typeflag (default a regular file). */
function tar(entries) {
  const parts = [];
  for (const { name, body = '', type = '0', link = '' } of entries) {
    const data = Buffer.from(body);
    const header = Buffer.alloc(512);
    header.write(name, 0);
    header.write('0000644\0', 100);
    header.write(`${data.length.toString(8).padStart(11, '0')}\0`, 124);
    header.write('00000000000\0', 136);
    header.write('        ', 148);
    header.write(type, 156);
    header.write(link, 157);
    header.write('ustar', 257);
    header.write('00', 263);
    const sum = header.reduce((total, byte) => total + byte, 0);
    header.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148);
    parts.push(header, data, Buffer.alloc((512 - (data.length % 512)) % 512));
  }
  parts.push(Buffer.alloc(1024));
  return Buffer.concat(parts);
}

/** An OCI layout archive (linux/amd64) with one uncompressed layer; `damage` flips a layer byte. */
function layout(files, damage = false) {
  const layer = tar(files);
  const config = JSON.stringify({
    created: '2024-01-02T03:04:05Z',
    architecture: 'amd64',
    os: 'linux',
    config: { Env: ['A=1'] },
    rootfs: { type: 'layers', diff_ids: [`sha256:${sha(layer)}`] },
  });
  const descriptor = (mediaType, body) => ({
    mediaType,
    digest: `sha256:${sha(body)}`,
    size: Buffer.byteLength(body),
  });
  const manifest = JSON.stringify({
    schemaVersion: 2,
    mediaType: 'application/vnd.oci.image.manifest.v1+json',
    config: descriptor('application/vnd.oci.image.config.v1+json', config),
    layers: [descriptor('application/vnd.oci.image.layer.v1.tar', layer)],
  });
  const index = JSON.stringify({
    schemaVersion: 2,
    manifests: [descriptor('application/vnd.oci.image.manifest.v1+json', manifest)],
  });
  const stored = Buffer.from(layer);
  if (damage) stored[600] ^= 1;
  const archive = tar([
    { name: 'blobs/', type: '5' },
    { name: 'blobs/sha256/', type: '5' },
    { name: 'oci-layout', body: '{"imageLayoutVersion":"1.0.0"}' },
    { name: 'index.json', body: index },
    { name: `blobs/sha256/${sha(config)}`, body: config },
    { name: `blobs/sha256/${sha(manifest)}`, body: manifest },
    { name: `blobs/sha256/${sha(layer)}`, body: stored },
  ]);
  return { archive, digest: `sha256:${sha(manifest)}` };
}

const rootfs = [
  { name: 'etc/', type: '5' },
  { name: 'etc/hostname', body: 'nestlet\n' },
  { name: 'etc/localtime', type: '2', link: '/usr/share/zoneinfo/UTC' },
];
const archives = {
  'good.tar': layout(rootfs),
  'v2.tar': layout([...rootfs, { name: 'app', body: 'v2' }]),
  'damaged-layer.tar': layout(rootfs, true),
  'escaping-link.tar': layout([{ name: 'a/link', type: '2', link: '../../../etc' }]),
  'escaping-path.tar': layout([{ name: '../evil', body: 'x' }]),
};
for (const [name, { archive, digest }] of Object.entries(archives)) {
  writeFileSync(join(out, name), archive);
  console.log(`${name} ${archive.length} bytes ${digest}`);
}
