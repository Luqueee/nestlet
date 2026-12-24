// Builds the programs of the macOS archive on an Apple Silicon Mac: `bun run release:macos-programs [--out DIR]`.
// DIR (default dist/macos/programs) gets bin/ with nestlet, nestletd, nestlet-net, nestlet-vz-helper and
// mke2fs, and notice/ with the licence texts of what they redistribute. macos-archive.ts packs both.
//
// Rust comes from rust-toolchain.toml with Cargo.lock, Go modules from go.sum, and e2fsprogs from the
// source that the Linux engine pins (scripts/engine/versions.env). Everything runs on macOS 13.
import { parseVersions } from '../engine/pack-lib';
import { mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { output, Steps } from '../lib/run';
import { fail, pins, requireTools } from '../lib/tools';

process.chdir(root);
const args = Bun.argv.slice(2);
if (args.length && (args[0] !== '--out' || args.length !== 2))
  fail('Usage: bun run release:macos-programs [--out DIR]', 2);
if (process.platform !== 'darwin' || process.arch !== 'arm64')
  fail('the programs of the macOS archive build only on an Apple Silicon Mac');
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const out = abs(args[1] ?? `${root}/dist/macos/programs`);
const work = `${root}/dist/macos/.work`;
const macos = '13.0';
const env = { MACOSX_DEPLOYMENT_TARGET: macos, SOURCE_DATE_EPOCH: '1765756800' };

const steps = new Steps((step, status) => `macOS programs failed at: ${step} (exit ${status})`);
requireTools(['rustup', 'go', 'swift', 'codesign', 'make', 'cc', 'curl', 'tar', 'otool', 'vtool']);
await rmrf(work);
await rmrf(out);
for (const dir of [work, `${out}/bin`, `${out}/notice`]) await mkdirp(dir);

const cargoHome = Bun.env.CARGO_HOME ?? `${Bun.env.HOME}/.cargo`;
const target = 'aarch64-apple-darwin';
const rustupHome = Bun.env.RUSTUP_HOME ?? `${Bun.env.HOME}/.rustup`;
const remap = [[root, '/nestlet'], [cargoHome, '/cargo'], [rustupHome, '/rustup']]
  .map(([from, to]) => `--remap-path-prefix=${from}=${to}`)
  .concat('-C strip=symbols')
  .join(' ');
await steps.run(
  'nestlet and nestletd',
  [
    'rustup', 'run', pins.rust, 'cargo', 'build', '--locked', '--release', '--target', target,
    '--target-dir', `${work}/target`, '-p', 'nestlet-runtime', '--bin', 'nestlet', '--bin', 'nestletd',
  ],
  { env: { ...env, RUSTFLAGS: remap, CARGO_INCREMENTAL: '0' } },
);
await steps.run('nestlet-net', ['bun', 'net/build.ts', 'aarch64-macos'], { cwd: `${root}/scripts` });
await steps.run('nestlet-vz-helper', ['bash', 'helpers/vz/build.sh']);

const v = parseVersions(await Bun.file(`${root}/scripts/engine/versions.env`).text());
const source = `${work}/e2fsprogs.tar.xz`;
const e2fs = `${work}/e2fsprogs-${v.E2FSPROGS_VERSION}`;
await steps.run('e2fsprogs source', ['curl', '-fsSL', '--retry', '3', '-o', source, v.E2FSPROGS_URL]);
if ((await sha256File(source)) !== v.E2FSPROGS_SHA256) fail(`${v.E2FSPROGS_URL} does not match its pinned SHA-256`);
await steps.run('e2fsprogs unpack', ['tar', '-xf', source, '-C', work]);
// A function newer than macOS 13 is an error, not a program that dies on the older system.
await steps.run(
  'e2fsprogs configure',
  [
    './configure', '--quiet', '--disable-nls', '--disable-fuse2fs', '--disable-uuidd', '--disable-defrag',
    '--without-libarchive', 'CFLAGS=-O2 -Werror=unguarded-availability-new',
  ],
  { cwd: e2fs, env },
);
await steps.run('e2fsprogs libraries', ['make', '-s', '-j4', 'libs'], { cwd: e2fs, env });
await steps.run('mke2fs', ['make', '-s', '-j4', '-C', 'misc', 'mke2fs'], { cwd: e2fs, env });
await steps.run('mke2fs symbols', ['strip', `${e2fs}/misc/mke2fs`]);

const programs = {
  nestlet: `${work}/target/${target}/release/nestlet`,
  nestletd: `${work}/target/${target}/release/nestletd`,
  'nestlet-net': `${root}/dist/net/aarch64-macos/nestlet-net`,
  'nestlet-vz-helper': `${root}/helpers/vz/.build/release/nestlet-vz-helper`,
  mke2fs: `${e2fs}/misc/mke2fs`,
};
for (const [name, from] of Object.entries(programs)) {
  const file = `${out}/bin/${name}`;
  await steps.run(name, ['cp', from, file]);
  await steps.run(`${name} is signed`, ['codesign', '--verify', '--strict', file]);
  const libraries = (await output(['otool', '-L', file])).split('\n').slice(1).map((line) => line.trim());
  const foreign = libraries.filter((line) => !/^\/(usr\/lib|System\/Library)\//.test(line));
  if (!libraries.length || foreign.length) fail(`${name} needs libraries that macOS does not have: ${foreign.join(', ')}`);
  const minimum = /minos (\S+)/.exec(await output(['vtool', '-show-build', file]))?.[1] ?? fail(`${name} names no macOS version`);
  if (Bun.semver.order(`${minimum}.0`, `${macos}.0`) > 0) fail(`${name} needs macOS ${minimum}, newer than ${macos}`);
}
await steps.run('nestlet-net notice', ['cp', `${root}/dist/net/aarch64-macos/NOTICE`, `${out}/notice/nestlet-net`]);
await steps.run('e2fsprogs notice', ['cp', `${e2fs}/NOTICE`, `${out}/notice/e2fsprogs`]);
console.log(out);
