// Packs the engine: `bun run engine:pack --third-party DIR [--sources DIR] [--out DIR] [--work DIR]`.
// DIR is what scripts/engine/build.ts wrote (static QEMU, passt, virtiofsd, e2fsprogs, firmware, licence texts).
// With the static `nestletd`, the Node addon and guest assets it makes
//   nestlet-engine-<version>-x86_64-linux.tar.gz (+ .sha256): bin/ firmware/ guest/ lib/ share/ MANIFEST.json NOTICE SOURCES.txt
//   nestlet-engine-<version>-sources.tar (+ .sha256): the source archives of the third-party programs
//   nestlet-ffi-<version>-x86_64-linux.so (+ .sha256): the C library that the Python SDK loads
//   MANIFEST.json (+ .sha256): the same manifest as in the engine archive, for independent pinning
// into --out (default dist/engine/<version>). Names are sorted and owner, mode and mtime fixed under
// `gzip -n`, so the same inputs give the same bytes; the third-party programs themselves are built
// from SHA-256 pinned sources in an image pinned by digest (scripts/engine/versions.env).
import { readdir } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { chmod, mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps, exec } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { guestFiles } from '../guest/manifest';
import { qboot, qbootSource } from '../guest/qboot';
import { engineManifest, notice, parseVersions, sourcesText } from './pack-lib';

const epoch = '1765756800';
const qemuRoms = ['bios-256k.bin', 'kvmvapic.bin', 'linuxboot_dma.bin', 'efi-virtio.rom'];
const programs = ['qemu-system-x86_64', 'qemu-img', 'passt', 'virtiofsd', 'debugfs'];
const usage = 'Usage: bun run engine:pack --third-party DIR [--sources DIR] [--addon FILE] [--out DIR] [--work DIR]';

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--third-party', '--sources', '--addon', '--out', '--work'].includes(args[i]) || args[i + 1] === undefined)
    fail(usage, 2);
  opts.set(args[i], args[i + 1]);
}
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const thirdParty = abs(opts.get('--third-party') ?? fail(usage, 2));
const sources = abs(opts.get('--sources') ?? `${thirdParty}/../sources`);
const addon = abs(opts.get('--addon') ?? `${root}/target/x86_64-unknown-linux-gnu/release/libnestlet_node.so`);
const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
const version = /^version = "([^"]+)"/m.exec(crate)?.[1] ?? fail('nestlet-runtime has no version');
const outDir = abs(opts.get('--out') ?? `${root}/dist/engine/${version}`);
const workDir = abs(opts.get('--work') ?? `${root}/dist/engine/.work`);
const name = `nestlet-engine-${version}-x86_64-linux.tar.gz`;
const sourcesName = `nestlet-engine-${version}-sources.tar`;
const addonName = `nestlet-addon-${version}-x86_64-linux.node`;
const libraryName = `nestlet-ffi-${version}-x86_64-linux.so`;

requireTools(['tar', 'gzip', 'cargo', 'curl']);
const steps = new Steps((step, status) => `engine pack failed at: ${step} (exit ${status})`);
const versions = parseVersions(await Bun.file(`${root}/scripts/engine/versions.env`).text());
await rmrf(workDir);
await rmrf(outDir);
await mkdirp(`${workDir}/stage/bin`);
await mkdirp(`${workDir}/stage/firmware`);
await mkdirp(`${workDir}/stage/share/qemu`);
await mkdirp(`${workDir}/stage/guest`);
await mkdirp(`${workDir}/stage/lib`);
await mkdirp(outDir);

const copy = async (from: string, to: string, mode: string) => {
  if (!(await Bun.file(from).exists())) fail(`${from} is missing`);
  await Bun.write(to, Bun.file(from));
  await chmod(mode, to);
};
// The static host of release:binaries, which this engine is paired with.
const hostTar = `${root}/dist/release/${version}/nestlet-${version}-x86_64-linux-musl.tar.gz`;
await steps.run('nestletd from the release tarball', ['tar', '-xzf', hostTar, '-C', `${workDir}`, 'bin/nestletd']);
await copy(`${workDir}/bin/nestletd`, `${workDir}/stage/bin/nestletd`, '755');
for (const program of programs) await copy(`${thirdParty}/bin/${program}`, `${workDir}/stage/bin/${program}`, '755');
// A package cannot carry links, and the host runs the program as mkfs.ext4.
await copy(`${thirdParty}/bin/mke2fs`, `${workDir}/stage/bin/mkfs.ext4`, '755');
for (const file of ['OVMF_CODE.fd', 'OVMF_VARS.fd']) await copy(`${thirdParty}/firmware/${file}`, `${workDir}/stage/firmware/${file}`, '644');
for (const file of qemuRoms) await copy(`${thirdParty}/share/qemu/${file}`, `${workDir}/stage/share/qemu/${file}`, '644');
for (const file of [...guestFiles.files, 'SHA256SUMS']) await copy(`${root}/dist/guest/${version}/${file}`, `${workDir}/stage/guest/${file}`, '644');

// Include the locked Rust dependency licences of the native addon, not only the engine tools.
const metadataResult = await exec(['cargo', 'metadata', '--locked', '--format-version', '1', '--filter-platform', 'x86_64-unknown-linux-gnu'], { stdout: 'pipe', stderr: 'pipe' });
if (metadataResult.status) fail(`cannot inspect addon dependencies: ${metadataResult.stderr}`);
type CargoPackage = { id: string; name: string; version: string; license: string | null; license_file: string | null; manifest_path: string; repository: string | null };
const metadata = JSON.parse(metadataResult.stdout) as {
  packages: CargoPackage[];
  resolve: { nodes: { id: string; deps: { pkg: string }[] }[] };
};
const rootPackage = metadata.packages.find((pkg) => pkg.name === 'nestlet-node') ?? fail('cargo metadata has no nestlet-node');
const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
const pending = [rootPackage.id];
const visited = new Set<string>();
const rustPackages: CargoPackage[] = [];
while (pending.length) {
  const id = pending.pop()!;
  if (visited.has(id)) continue;
  visited.add(id);
  const pkg = packages.get(id) ?? fail(`cargo metadata is missing ${id}`);
  const node = nodes.get(id) ?? fail(`cargo metadata has no dependency graph for ${id}`);
  rustPackages.push(pkg);
  pending.push(...node.deps.map((dep) => dep.pkg));
}
rustPackages.sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
const rustNotices: [string, string][] = [];
for (const pkg of rustPackages) {
  const directory = dirname(pkg.manifest_path);
  const files = (await readdir(directory, { withFileTypes: true }))
    .filter((entry) => entry.isFile() && /^(LICENSE|COPYING|NOTICE)([._-].*)?$/i.test(entry.name))
    .map((entry) => join(directory, entry.name));
  if (pkg.license_file && !files.includes(pkg.license_file)) files.push(pkg.license_file);
  const licenses = await Promise.all(files.sort().map(async (file) => `${file.split('/').at(-1)}:\n${await Bun.file(file).text()}`));
  rustNotices.push([`${pkg.name} ${pkg.version}`, [
    `Licence: ${pkg.license ?? (licenses.length ? 'see licence files' : 'not declared in Cargo metadata')}`,
    ...(pkg.repository ? [`Source: ${pkg.repository}`] : []),
    ...licenses,
  ].join('\n')]);
}

const texts: [string, string][] = [];
for (const file of [...new Bun.Glob('*').scanSync({ cwd: `${thirdParty}/notice` })].sort())
  texts.push([file, await Bun.file(`${thirdParty}/notice/${file}`).text()]);
const firmware = await qbootSource(steps, workDir);
await Bun.write(`${workDir}/stage/NOTICE`, notice(versions, [...texts, ...firmware.licences, ...rustNotices]));
const packageFiles = ['packages.txt', 'package-licenses.txt', 'package-urls.txt', 'virtiofsd-packages.txt'];
const extra = (await Promise.all(packageFiles.map((file) => Bun.file(`${thirdParty}/${file}`).text()))).join('\n');
await Bun.write(`${workDir}/stage/SOURCES.txt`, sourcesText(version, versions, extra));
await chmod('644', `${workDir}/stage/NOTICE`);
await chmod('644', `${workDir}/stage/SOURCES.txt`);

const manifest = await engineManifest(`${workDir}/stage`, version);
await Bun.write(`${workDir}/stage/MANIFEST.json`, manifest);
await chmod('644', `${workDir}/stage/MANIFEST.json`);
await Bun.write(`${outDir}/MANIFEST.json`, manifest);
await Bun.write(`${outDir}/MANIFEST.json.sha256`, `${await sha256File(`${outDir}/MANIFEST.json`)}  MANIFEST.json\n`);

// The addon is pinned separately: it must not be copied into every sealed engine asset set.
await copy(addon, `${workDir}/stage/lib/nestlet.node`, '755');
await copy(addon, `${outDir}/${addonName}`, '755');
await copy(`${root}/target/x86_64-unknown-linux-gnu/release/libnestlet_ffi.so`, `${outDir}/${libraryName}`, '755');

const tar = (dir: string, file: string, members: string[]) => [
  'tar', '--sort=name', `--mtime=@${epoch}`, '--owner=0', '--group=0', '--numeric-owner', '--format=gnu',
  '-C', dir, '-cf', file, ...members,
];
await steps.run('tar', tar(`${workDir}/stage`, `${workDir}/${name.slice(0, -3)}`, ['bin', 'firmware', 'guest', 'lib', 'share', 'MANIFEST.json', 'NOTICE', 'SOURCES.txt']));
await steps.run('gzip -n', ['gzip', '-n', '-9', `${workDir}/${name.slice(0, -3)}`]);
const archives = [...new Bun.Glob('*').scanSync({ cwd: sources })].sort();
await steps.run('sources tar', [
  ...tar(sources, `${outDir}/${sourcesName}`, archives),
  '-C', dirname(resolve(firmware.tarball)), qboot.name,
  // scripts/guest and scripts/lib build qboot.rom, which is GPL.
  '-C', root, 'Cargo.lock', 'scripts/guest', 'scripts/lib',
]);
await Bun.write(`${outDir}/${name}`, Bun.file(`${workDir}/${name}`));
for (const file of [name, sourcesName, addonName, libraryName]) {
  const line = `${await sha256File(`${outDir}/${file}`)}  ${file}\n`;
  await Bun.write(`${outDir}/${file}.sha256`, line);
  console.log(line.trim());
}
console.log(outDir);
