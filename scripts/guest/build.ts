// Reproducible guest assets: `bun run guest:build [--arch aarch64] [--out DIR] [--work DIR]`.
// Writes kernel, initramfs.cpio.gz, boot.qcow2, blank.qcow2, qboot.rom and SHA256SUMS into DIR
// (default dist/guest/<manifest version>); --work is scratch space (default dist/guest/.work).
// With --arch aarch64, the guest of a macOS host: an uncompressed arm64 kernel and raw sparse disks,
// in dist/guest/<manifest version>/aarch64. Without it, x86-64.
//
// Inputs, all pinned: Rust 1.99.1 (rust-toolchain.toml) with Cargo.lock, zig 0.14.1 and cargo-zigbuild
// (setup:ci), the linux tarball of kernel.ts and the qboot tarball of qboot.ts by SHA-256, and the builder image by
// digest (the arm64 compiler, which it lacks, by the date of an Ubuntu archive snapshot). The guest binaries are
// static musl (the rig's recipe, crates/nestlet-rig/src/guest_build.rs); the initramfs holds what the
// control fixture's does (init, process, agent) plus nestlet-oci-prepare, as the rig lays it out.
//
// NESTLET_GUEST_KERNEL_DIR=DIR reuses the kernel in DIR, or builds it and leaves it there. Only CI sets it:
// its cache key covers the recipe and guest:check compares the kernel with the pinned digest.
import { chmod, ls, mkdirp, rmrf } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps } from '../lib/run';
import { fail, pins, requireTools } from '../lib/tools';
import { kernel, kernelVersion } from './kernel';
import { assetDigest, guestFiles, manifestPath } from './manifest';
import { qbootTarball } from './qboot';

// The image the control and readiness fixtures pin; compiler, linker, gzip and mke2fs come from it.
const builder =
  'catthehacker/ubuntu@sha256:a17ca1ab0676e450e5383024da90a53521edbbcf1e85b13a4d4a20bd5663eaa9';
// What an image and everything its machine writes can use. Sparse: the file is about 6 MB, 50 KB compressed.
const blankMiB = 16 * 1024;
const epoch = '1765756800';

process.chdir(root);
const args = Bun.argv.slice(2);
const opts = new Map<string, string>();
for (let i = 0; i < args.length; i += 2) {
  if (!['--arch', '--out', '--work'].includes(args[i]) || args[i + 1] === undefined ||
    (args[i] === '--arch' && args[i + 1] !== 'aarch64'))
    fail('Usage: bun run guest:build [--arch aarch64] [--out DIR] [--work DIR]', 2);
  opts.set(args[i], args[i + 1]);
}
const arm = opts.has('--arch');
const arch = arm ? 'aarch64' : 'x86_64';
const target = `${arch}-unknown-linux-musl`;
// The version is the crate's; a placeholder manifest is fine here, so no strict parse.
const { version } = JSON.parse(await Bun.file(manifestPath).text()) as { version: string };
const out = opts.get('--out') ?? `${root}/dist/guest/${version}${arm ? '/aarch64' : ''}`;
const work = opts.get('--work') ?? `${root}/dist/guest/.work${arm ? '-aarch64' : ''}`;
const cache = Bun.env.NESTLET_GUEST_CACHE ?? `${Bun.env.HOME}/.cache/nestlet-guest`;
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const kernelDir = Bun.env.NESTLET_GUEST_KERNEL_DIR ? abs(Bun.env.NESTLET_GUEST_KERNEL_DIR) : undefined;
const reuseKernel = kernelDir !== undefined && (await Bun.file(`${kernelDir}/kernel`).exists());

const steps = new Steps((step, status) => `guest build failed at: ${step} (exit ${status})`);
requireTools(['rustup', 'cargo-zigbuild', 'zig', 'docker', 'curl']);

const outDir = abs(out);
const workDir = abs(work);
await rmrf(workDir);
await mkdirp(`${workDir}/root`);
await mkdirp(`${workDir}/out`);
await mkdirp(outDir);
// The aarch64 files live in a directory inside the x86-64 one.
for (const name of ls(outDir)) if (name !== 'aarch64') await rmrf(`${outDir}/${name}`);
await mkdirp(cache);

// 1. The kernel source, checked against its pinned digest.
steps.begin('kernel source');
const tarball = `${cache}/linux-${kernelVersion}.tar.xz`;
if (!reuseKernel && (!(await Bun.file(tarball).exists()) || (await sha256File(tarball)) !== kernel.sha256)) {
  await steps.run('download the kernel source', ['curl', '-fsSL', '--retry', '3', '-o', tarball, kernel.url]);
  if ((await sha256File(tarball)) !== kernel.sha256) fail(`${tarball}: SHA-256 differs from the pinned one`);
}

const qbootSourcePath = arm ? undefined : await qbootTarball(steps);

// 2. The guest binaries: the rig's musl build with every build path remapped, so the bytes do not
// depend on where the checkout, the scratch directory or the cargo home are.
const cargoHome = Bun.env.CARGO_HOME ?? `${Bun.env.HOME}/.cargo`;
const remap = [[root, '/nestlet'], [workDir, '/work'], [cargoHome, '/cargo']]
  .map(([from, to]) => `--remap-path-prefix=${from}=${to}`)
  .join(' ');
await steps.run(
  'agent and nestlet-oci-prepare (musl, zigbuild)',
  [
    'rustup', 'run', pins.rust, 'cargo', 'zigbuild', '--locked', '--release', '--target', target,
    '--target-dir', `${workDir}/target`,
    '-p', 'nestlet-agent', '--bin', 'nestlet-agent', '-p', 'nestlet-images', '--bin', 'nestlet-oci-prepare',
  ],
  { env: { RUSTFLAGS: remap, CARGO_INCREMENTAL: '0', SOURCE_DATE_EPOCH: epoch } },
);
const bin = `${workDir}/target/${target}/release`;
const fixtures = `${root}/crates/nestlet-runtime/tests/fixtures/control`;
for (const name of ['init', 'process']) {
  await steps.run(`${name} (zig cc, baseline ${arch})`, [
    'zig', 'cc', '-target', `${arch}-linux-musl`, `-mcpu=${arm ? 'generic' : 'x86_64'}`, '-static', '-Os', '-Wall', '-Wextra', '-Werror',
    '-Wl,--build-id=none', '-o', `${workDir}/root/${name}`, `${fixtures}/${name}.c`,
  ]);
}
await Bun.write(`${workDir}/root/agent`, Bun.file(`${bin}/nestlet-agent`));
await Bun.write(`${workDir}/root/nestlet-oci-prepare`, Bun.file(`${bin}/nestlet-oci-prepare`));
for (const name of ['init', 'process', 'agent', 'nestlet-oci-prepare']) await chmod('755', `${workDir}/root/${name}`);

// 3. Kernel, initramfs archive, disks and firmware, in the pinned image (network only for its apt tools).
await steps.run('kernel, initramfs, disks and firmware (builder image)', [
  'docker', 'run', '--rm', '--pull=missing',
  '-v', reuseKernel ? `${kernelDir}:/in/kernel:ro` : `${tarball}:/in/linux.tar.xz:ro`,
  '-v', `${workDir}/root:/in/root:ro`,
  ...(qbootSourcePath ? ['-v', `${qbootSourcePath}:/in/qboot.tar.gz:ro`] : []),
  '-v', `${import.meta.dir}/container.ts:/container.ts:ro`,
  '-v', `${workDir}/out:/out`,
  '-e', `ARCH=${arch}`, '-e', `KERNEL_VERSION=${kernelVersion}`, '-e', `BUILDER=${builder}`, '-e', `BLANK_MIB=${blankMiB}`,
  '-e', `HOST_UID=${process.getuid!()}`, '-e', `HOST_GID=${process.getgid!()}`,
  builder, 'node', '/container.ts',
]);

steps.begin('result');
if (kernelDir && !reuseKernel) {
  await mkdirp(kernelDir);
  for (const name of ['kernel.config', 'kernel'])
    await Bun.write(`${kernelDir}/${name}`, Bun.file(`${workDir}/out/${name}`));
}
const files = guestFiles[arm ? 'aarch64_files' : 'files'];
await steps.run('copy the result', [
  'cp', '--sparse=always', // blank.raw is 16 GiB
  ...[...files, 'kernel.config', 'tool-versions.txt'].map((name) => `${workDir}/out/${name}`), outDir,
]);
// A comment to `sha256sum -c`, which would compare a raw disk's digest with a plain SHA-256.
const sums = await Promise.all(files.map(async (name) =>
  `${name.endsWith('.raw') ? '# sparse digest (scripts/lib/hash.ts), not a plain SHA-256: ' : ''}${await assetDigest(`${outDir}/${name}`)}  ${name}\n`));
await Bun.write(`${outDir}/SHA256SUMS`, sums.join(''));
console.log(`${outDir}\n${sums.join('')}`);
