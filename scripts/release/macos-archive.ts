// Packs the macOS archive on Linux: `bun run release:macos-archive [--programs DIR] [--guest DIR] [--out DIR]`.
// From the programs of macos-programs.ts (default dist/macos/programs) and the ARM64 guest of
// `guest:build --arch aarch64` (default dist/guest/<version>/aarch64) it writes into --out (default
// dist/macos/<version>), each with its .sha256:
//   nestlet-<version>-aarch64-macos.tar.gz: bin/ share/nestlet/guest/<version>/ share/licenses/nestlet/ README
//   nestlet-<version>-aarch64-macos-sources.tar: the source of the guest's kernel, its configuration and recipe
// Equal inputs give equal bytes.
import { parseVersions } from '../engine/pack-lib';
import { mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { kernelSource, linux } from './kernel-source';
import { notice, packStage, plainTar, readme, sourcesName, sourcesText } from './macos-lib';

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--programs', '--guest', '--out'].includes(args[i]) || args[i + 1] === undefined)
    fail('Usage: bun run release:macos-archive [--programs DIR] [--guest DIR] [--out DIR]', 2);
  opts.set(args[i], args[i + 1]);
}
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
const version = /^version = "([^"]+)"/m.exec(crate)?.[1] ?? fail('nestlet-runtime has no version');
const programs = abs(opts.get('--programs') ?? `${root}/dist/macos/programs`);
const guest = abs(opts.get('--guest') ?? `${root}/dist/guest/${version}/aarch64`);
const outDir = abs(opts.get('--out') ?? `${root}/dist/macos/${version}`);
const work = `${root}/dist/macos/.work`;
const stage = `${work}/stage`;
const name = `nestlet-${version}-aarch64-macos.tar.gz`;
const licences = `${stage}/share/licenses/nestlet`;
const guestDir = `${stage}/share/nestlet/guest/${version}`;

const steps = new Steps((step, status) => `macOS archive failed at: ${step} (exit ${status})`);
requireTools(['tar', 'gzip', 'curl', 'cp']);
await rmrf(work);
await rmrf(outDir);
for (const dir of [`${stage}/bin`, guestDir, licences, `${work}/sources`, outDir]) await mkdirp(dir);

const bins = ['nestlet', 'nestletd', 'nestlet-net', 'nestlet-vz-helper', 'mke2fs'];
await steps.run('programs', ['cp', ...bins.map((b) => `${programs}/bin/${b}`), `${stage}/bin`]);
await steps.run('guest', [
  'cp', '--sparse=always', ...['kernel', 'initramfs.cpio.gz', 'boot.raw', 'blank.raw'].map((f) => `${guest}/${f}`), guestDir,
]);

const { tarball, licences: kernelTexts } = await kernelSource(steps, work);
const texts: [string, string][] = [];
for (const file of ['e2fsprogs', 'nestlet-net']) texts.push([file, await Bun.file(`${programs}/notice/${file}`).text()]);
texts.push(...kernelTexts);
const v = parseVersions(await Bun.file(`${root}/scripts/engine/versions.env`).text());
const e2fsprogs = { version: v.E2FSPROGS_VERSION, url: v.E2FSPROGS_URL, sha256: v.E2FSPROGS_SHA256 };
await Bun.write(`${licences}/NOTICE`, notice(texts));
await Bun.write(`${licences}/SOURCES.txt`, sourcesText(version, e2fsprogs, linux));
await Bun.write(`${stage}/README`, readme(version));

await packStage(steps, stage, `${work}/${name.slice(0, -3)}`);
await steps.run('gzip -n', ['gzip', '-n', '-9', `${work}/${name.slice(0, -3)}`]);
await steps.run('archive', ['mv', `${work}/${name}`, outDir]);
await steps.run('sources', ['cp', tarball, `${guest}/kernel.config`, `${work}/sources`]);
await steps.run('sources tar', [
  ...plainTar(`${work}/sources`, `${outDir}/${sourcesName(version)}`, [linux.name, 'kernel.config']),
  '-C', root, 'scripts/guest', 'scripts/lib',
]);
for (const file of [name, sourcesName(version)]) {
  const line = `${await sha256File(`${outDir}/${file}`)}  ${file}\n`;
  await Bun.write(`${outDir}/${file}.sha256`, line);
  console.log(line.trim());
}
console.log(outDir);
