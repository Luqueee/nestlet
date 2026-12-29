// Builds the Windows archive on Linux:
//   bun run release:windows-archive [--third-party DIR] [--guest DIR] [--out DIR]
// From the output of engine/windows.ts (default dist/windows/third-party, its source archives next to it in
// sources/) and the x86-64 guest of guest:build (default dist/guest/<version>) it writes into --out (default
// dist/windows/<version>), each with its .sha256:
//   nestlet-<version>-x86_64-windows.zip: bin/ share/qemu/ share/nestlet/guest/<version>/ share/licenses/nestlet/ README
// The guest is the published one, so it has qboot.rom too, which a Windows host does not use.
//   nestlet-<version>-x86_64-windows-sources.tar: the sources that the engine's do not have
// nestlet, nestletd and nestlet-signin are built here, like binaries.ts builds those of Linux.
import { parseVersions } from '../engine/pack-lib';
import { guestFiles } from '../guest/manifest';
import { qboot, qbootSource } from '../guest/qboot';
import { ls, mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps } from '../lib/run';
import { fail, pins, requireTools } from '../lib/tools';
import { kernelSource, linux } from './kernel-source';
import { plainTar } from './macos-lib';
import { archiveName, libraries, notice, packZip, readme, sourcesName, sourcesText } from './windows-lib';

const target = 'x86_64-pc-windows-gnu';

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--third-party', '--guest', '--out'].includes(args[i]) || args[i + 1] === undefined)
    fail('Usage: bun run release:windows-archive [--third-party DIR] [--guest DIR] [--out DIR]', 2);
  opts.set(args[i], args[i + 1]);
}
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
const version = /^version = "([^"]+)"/m.exec(crate)?.[1] ?? fail('nestlet-runtime has no version');
const thirdParty = abs(opts.get('--third-party') ?? `${root}/dist/windows/third-party`);
const sources = `${thirdParty}/../sources`;
const guest = abs(opts.get('--guest') ?? `${root}/dist/guest/${version}`);
const outDir = abs(opts.get('--out') ?? `${root}/dist/windows/${version}`);
const work = `${root}/dist/windows/.work`;
const stage = `${work}/stage`;
const licences = `${stage}/share/licenses/nestlet`;
const guestDir = `${stage}/share/nestlet/guest/${version}`;

const steps = new Steps((step, status) => `Windows archive failed at: ${step} (exit ${status})`);
requireTools(['rustup', 'cargo-zigbuild', 'zig', 'go', 'python3', 'tar', 'curl', 'cp']);
await rmrf(work);
await rmrf(outDir);
for (const dir of [`${stage}/bin`, `${stage}/share`, guestDir, licences, `${work}/sources`, outDir]) await mkdirp(dir);

const cargoHome = Bun.env.CARGO_HOME ?? `${Bun.env.HOME}/.cargo`;
const remap = [[root, '/nestlet'], [work, '/work'], [cargoHome, '/cargo']]
  .map(([from, to]) => `--remap-path-prefix=${from}=${to}`)
  .concat('-C strip=symbols')
  .join(' ');
const bins = ['nestlet', 'nestletd', 'nestlet-signin'];
await steps.run(
  'nestlet, nestletd and nestlet-signin (zigbuild)',
  [
    'rustup', 'run', pins.rust, 'cargo', 'zigbuild', '--locked', '--release', '--target', target,
    '--target-dir', `${work}/target`, '-p', 'nestlet-runtime', ...bins.flatMap((b) => ['--bin', b]),
  ],
  // The assembly of aws-lc comes assembled in its crate, so no build needs NASM.
  { env: { RUSTFLAGS: remap, CARGO_INCREMENTAL: '0', SOURCE_DATE_EPOCH: '1765756800', AWS_LC_SYS_PREBUILT_NASM: '1' } },
);
await steps.run('nestlet-net', ['bun', `${root}/scripts/net/build.ts`, 'x86_64-windows']);
const net = `${root}/dist/net/x86_64-windows`;

await steps.run('programs', [
  'cp', ...bins.map((b) => `${work}/target/${target}/release/${b}.exe`), `${net}/nestlet-net.exe`,
  ...['qemu-system-x86_64', 'qemu-img', 'mke2fs'].map((b) => `${thirdParty}/bin/${b}.exe`), `${stage}/bin`,
]);
await steps.run('QEMU data', ['cp', '-r', `${thirdParty}/share/qemu`, `${stage}/share`]);
await steps.run('guest', ['cp', ...guestFiles.files.map((f) => `${guest}/${f}`), guestDir]);

const { tarball, licences: kernelTexts } = await kernelSource(steps, work);
const firmware = await qbootSource(steps, work);
const texts: [string, string][] = [];
for (const file of ls(`${thirdParty}/notice`).sort()) texts.push([file, await Bun.file(`${thirdParty}/notice/${file}`).text()]);
texts.push(['nestlet-net', await Bun.file(`${net}/NOTICE`).text()], ...kernelTexts, ...firmware.licences);
const v = parseVersions(await Bun.file(`${root}/scripts/engine/versions.env`).text());
await Bun.write(`${licences}/NOTICE`, notice(texts));
await Bun.write(`${licences}/SOURCES.txt`, sourcesText(version, v, await Bun.file(`${thirdParty}/packages.txt`).text(), linux));
await Bun.write(`${stage}/README`, readme(version));
await packZip(steps, stage, `${outDir}/${archiveName(version)}`);

const archives = libraries.map((key) => v[`${key}_URL`].slice(v[`${key}_URL`].lastIndexOf('/') + 1));
await steps.run('sources', [
  'cp', ...archives.map((f) => `${sources}/${f}`), tarball, firmware.tarball, `${guest}/kernel.config`, `${work}/sources`,
]);
await steps.run('sources tar', [
  ...plainTar(`${work}/sources`, `${outDir}/${sourcesName(version)}`, [...archives, linux.name, qboot.name, 'kernel.config']),
  '-C', root, 'scripts/engine', 'scripts/guest', 'scripts/lib',
]);
for (const file of [archiveName(version), sourcesName(version)]) {
  const line = `${await sha256File(`${outDir}/${file}`)}  ${file}\n`;
  await Bun.write(`${outDir}/${file}.sha256`, line);
  console.log(line.trim());
}
console.log(outDir);
