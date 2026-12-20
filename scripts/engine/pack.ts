// Packs the engine: `bun run engine:pack --third-party DIR [--sources DIR] [--out DIR] [--work DIR]`.
// DIR is what scripts/engine/build.ts wrote (static QEMU, passt, virtiofsd, e2fsprogs, firmware, licence texts).
// With the static `nestlet-host` of `release:binaries` and the guest assets of `guest:build` it makes
//   nestlet-engine-<version>-x86_64-linux.tar.gz (+ .sha256): bin/ firmware/ guest/ share/ NOTICE SOURCES.txt
//   nestlet-engine-<version>-sources.tar (+ .sha256): the source archives of the third-party programs
// into --out (default dist/engine/<version>). Names are sorted and owner, mode and mtime fixed under
// `gzip -n`, so the same inputs give the same bytes; the third-party programs themselves are built
// from SHA-256 pinned sources in an image pinned by digest (scripts/engine/versions.env).
import { chmod, mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { notice, parseVersions, sourcesText } from './pack-lib';

const epoch = '1765756800';
const guestFiles = ['kernel', 'initramfs.cpio.gz', 'boot.qcow2', 'blank.qcow2', 'SHA256SUMS'];
const qemuRoms = ['bios-256k.bin', 'kvmvapic.bin', 'linuxboot_dma.bin', 'efi-virtio.rom'];
const programs = ['qemu-system-x86_64', 'qemu-img', 'passt', 'virtiofsd', 'debugfs'];
const usage = 'Usage: bun run engine:pack --third-party DIR [--sources DIR] [--out DIR] [--work DIR]';

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--third-party', '--sources', '--out', '--work'].includes(args[i]) || args[i + 1] === undefined)
    fail(usage, 2);
  opts.set(args[i], args[i + 1]);
}
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const thirdParty = abs(opts.get('--third-party') ?? fail(usage, 2));
const sources = abs(opts.get('--sources') ?? `${thirdParty}/../sources`);
const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
const version = /^version = "([^"]+)"/m.exec(crate)?.[1] ?? fail('nestlet-runtime has no version');
const outDir = abs(opts.get('--out') ?? `${root}/dist/engine/${version}`);
const workDir = abs(opts.get('--work') ?? `${root}/dist/engine/.work`);
const name = `nestlet-engine-${version}-x86_64-linux.tar.gz`;
const sourcesName = `nestlet-engine-${version}-sources.tar`;

requireTools(['tar', 'gzip']);
const steps = new Steps((step, status) => `engine pack failed at: ${step} (exit ${status})`);
const versions = parseVersions(await Bun.file(`${root}/scripts/engine/versions.env`).text());
await rmrf(workDir);
await rmrf(outDir);
await mkdirp(`${workDir}/stage/bin`);
await mkdirp(`${workDir}/stage/firmware`);
await mkdirp(`${workDir}/stage/share/qemu`);
await mkdirp(`${workDir}/stage/guest`);
await mkdirp(outDir);

const copy = async (from: string, to: string, mode: string) => {
  if (!(await Bun.file(from).exists())) fail(`${from} is missing`);
  await Bun.write(to, Bun.file(from));
  await chmod(mode, to);
};
// The static host of release:binaries, which this engine is paired with.
const hostTar = `${root}/dist/release/${version}/nestlet-${version}-x86_64-linux-musl.tar.gz`;
await steps.run('nestlet-host from the release tarball', ['tar', '-xzf', hostTar, '-C', `${workDir}`, 'bin/nestlet-host']);
await copy(`${workDir}/bin/nestlet-host`, `${workDir}/stage/bin/nestlet-host`, '755');
for (const program of programs) await copy(`${thirdParty}/bin/${program}`, `${workDir}/stage/bin/${program}`, '755');
// A package cannot carry links, and the host runs the program as mkfs.ext4.
await copy(`${thirdParty}/bin/mke2fs`, `${workDir}/stage/bin/mkfs.ext4`, '755');
for (const file of ['OVMF_CODE.fd', 'OVMF_VARS.fd']) await copy(`${thirdParty}/firmware/${file}`, `${workDir}/stage/firmware/${file}`, '644');
for (const file of qemuRoms) await copy(`${thirdParty}/share/qemu/${file}`, `${workDir}/stage/share/qemu/${file}`, '644');
for (const file of guestFiles) await copy(`${root}/dist/guest/${version}/${file}`, `${workDir}/stage/guest/${file}`, '644');

const texts: [string, string][] = [];
for (const file of [...new Bun.Glob('*').scanSync({ cwd: `${thirdParty}/notice` })].sort())
  texts.push([file, await Bun.file(`${thirdParty}/notice/${file}`).text()]);
await Bun.write(`${workDir}/stage/NOTICE`, notice(versions, texts));
const packages = ['packages.txt', 'package-licenses.txt', 'package-urls.txt', 'virtiofsd-packages.txt'];
const extra = (await Promise.all(packages.map((file) => Bun.file(`${thirdParty}/${file}`).text()))).join('\n');
await Bun.write(`${workDir}/stage/SOURCES.txt`, sourcesText(version, versions, extra));
await chmod('644', `${workDir}/stage/NOTICE`);
await chmod('644', `${workDir}/stage/SOURCES.txt`);

const tar = (dir: string, file: string, members: string[]) => [
  'tar', '--sort=name', `--mtime=@${epoch}`, '--owner=0', '--group=0', '--numeric-owner', '--format=gnu',
  '-C', dir, '-cf', file, ...members,
];
await steps.run('tar', tar(`${workDir}/stage`, `${workDir}/${name.slice(0, -3)}`, ['bin', 'firmware', 'guest', 'share', 'NOTICE', 'SOURCES.txt']));
await steps.run('gzip -n', ['gzip', '-n', '-9', `${workDir}/${name.slice(0, -3)}`]);
const archives = [...new Bun.Glob('*').scanSync({ cwd: sources })].sort();
await steps.run('sources tar', tar(sources, `${outDir}/${sourcesName}`, archives));
await Bun.write(`${outDir}/${name}`, Bun.file(`${workDir}/${name}`));
for (const file of [name, sourcesName]) {
  const line = `${await sha256File(`${outDir}/${file}`)}  ${file}\n`;
  await Bun.write(`${outDir}/${file}.sha256`, line);
  console.log(line.trim());
}
console.log(outDir);
