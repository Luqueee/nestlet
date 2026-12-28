// Reproducible release binaries: `bun run release:binaries [--out DIR] [--work DIR]`.
// `--branch NAME --commit SHA` makes a branch build: its version is <crate version>+<commit, 8 characters>.
// Writes nestlet-<version>-x86_64-linux-musl.tar.gz (bin/nestlet, bin/nestletd, README) and
// nestlet-<version>-x86_64-linux-musl.tar.gz.sha256 into DIR (default dist/release/<crate version>).
//
// Same recipe as the guest binaries (scripts/guest/build.ts): Rust from rust-toolchain.toml, Cargo.lock
// (--locked), zig 0.14.1 + cargo-zigbuild for a static musl link, every build path remapped, and a tar
// with sorted names, fixed owner, mode and mtime under `gzip -n`, so equal sources give equal bytes.
import { chmod, mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps } from '../lib/run';
import { fail, pins, requireTools } from '../lib/tools';

const target = 'x86_64-unknown-linux-musl';
const epoch = '1765756800';
const bins = ['nestlet', 'nestletd'];

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--out', '--work', '--branch', '--commit'].includes(args[i]) || args[i + 1] === undefined)
    fail('Usage: bun run release:binaries [--out DIR] [--work DIR] [--branch NAME --commit SHA]', 2);
  opts.set(args[i], args[i + 1]);
}
const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
const [branch, commit] = [opts.get('--branch'), opts.get('--commit')];
if (Boolean(branch) !== Boolean(commit) || !/^([0-9a-f]{40})?$/.test(commit ?? ''))
  fail('a branch build needs --branch and --commit with the full SHA', 2);
const base = /^version = "([^"]+)"/m.exec(crate)?.[1] ?? fail('nestlet-runtime has no version');
const version = commit ? `${base}+${commit.slice(0, 8)}` : base;
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const outDir = abs(opts.get('--out') ?? `${root}/dist/release/${version}`);
const workDir = abs(opts.get('--work') ?? `${root}/dist/release/.work`);
const name = `nestlet-${version}-x86_64-linux-musl.tar.gz`;

const steps = new Steps((step, status) => `release build failed at: ${step} (exit ${status})`);
requireTools(['rustup', 'cargo-zigbuild', 'zig', 'tar', 'gzip']);
await rmrf(workDir);
await rmrf(outDir);
await mkdirp(`${workDir}/stage/bin`);
await mkdirp(outDir);

const cargoHome = Bun.env.CARGO_HOME ?? `${Bun.env.HOME}/.cargo`;
const remap = [[root, '/nestlet'], [workDir, '/work'], [cargoHome, '/cargo']]
  .map(([from, to]) => `--remap-path-prefix=${from}=${to}`)
  .concat('-C strip=symbols')
  .join(' ');
await steps.run(
  'nestlet and nestletd (musl, zigbuild)',
  [
    'rustup', 'run', pins.rust, 'cargo', 'zigbuild', '--locked', '--release', '--target', target,
    '--target-dir', `${workDir}/target`, '-p', 'nestlet-runtime', ...bins.flatMap((b) => ['--bin', b]),
  ],
  {
    env: {
      RUSTFLAGS: remap, CARGO_INCREMENTAL: '0', SOURCE_DATE_EPOCH: epoch,
      ...(branch && commit && { NESTLET_BUILD_BRANCH: branch, NESTLET_BUILD_COMMIT: commit }),
    },
  },
);

steps.begin('archive');
for (const b of bins) {
  await Bun.write(`${workDir}/stage/bin/${b}`, Bun.file(`${workDir}/target/${target}/release/${b}`));
  await chmod('755', `${workDir}/stage/bin/${b}`);
}
await Bun.write(
  `${workDir}/stage/README`,
  `nestlet ${version} for Linux x86-64 (static).\n\n` +
  `  bin/nestlet       the CLI\n  bin/nestletd  the host it talks to\n\n` +
  `Put both on PATH, then run \`nestlet daemon install --user\` to fetch the guest assets.\n` +
  `https://github.com/tinfra-dev/nestlet\n`,
);
await chmod('644', `${workDir}/stage/README`);
await steps.run('tar', [
  'tar', '--sort=name', `--mtime=@${epoch}`, '--owner=0', '--group=0', '--numeric-owner',
  '--format=gnu', '-C', `${workDir}/stage`, '-cf', `${workDir}/${name.slice(0, -3)}`, ...['README', ...bins.map((b) => `bin/${b}`)],
]);
await steps.run('gzip -n', ['gzip', '-n', '-9', `${workDir}/${name.slice(0, -3)}`]);
await Bun.write(`${outDir}/${name}`, Bun.file(`${workDir}/${name}`));
const line = `${await sha256File(`${outDir}/${name}`)}  ${name}\n`;
await Bun.write(`${outDir}/${name}.sha256`, line);
console.log(`${outDir}\n${line}`);
