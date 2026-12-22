// Builds the static third-party programs of the engine in the pinned Alpine image.
// Usage: bun scripts/engine/build.ts OUT_DIR [SOURCES_DIR]
// OUT_DIR gets bin/, firmware/, notice/ and the package lists; SOURCES_DIR caches the downloaded source
// archives (default OUT_DIR/../sources) and is what the release publishes as the engine's sources.
// QEMU, passt and e2fsprogs are built in one container; virtiofsd (Rust) is built in a second
// container of the same image, so its dependency archives can be published with the sources.
import { mkdirp } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { exec } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { buildContainer } from './container';
import { parseVersions } from './pack-lib';

const here = import.meta.dir;
const usage = 'Usage: bun scripts/engine/build.ts OUT_DIR [SOURCES_DIR]';
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const out = abs(Bun.argv[2] ?? fail(usage, 2));
const sources = abs(Bun.argv[3] ?? `${out}/../sources`);
const v = parseVersions(await Bun.file(`${here}/versions.env`).text());
const epoch = '1767225600';

requireTools(['docker', 'curl']);
await mkdirp(`${out}/bin`);
await mkdirp(`${out}/notice`);
await mkdirp(sources);

async function fetchPinned(url: string, sha256: string): Promise<void> {
  const file = `${sources}/${url.slice(url.lastIndexOf('/') + 1)}`;
  if (!(await Bun.file(file).exists())) {
    const { status } = await exec(['curl', '-fsSL', '--retry', '3', '-o', file, url]);
    if (status) fail(`${url} could not be downloaded`);
  }
  if ((await sha256File(file)) !== sha256) {
    fail(`${file} does not match its pinned SHA-256`);
  }
}
for (const key of ['QEMU', 'PASST', 'E2FSPROGS', 'PCRE2', 'VIRTIOFSD', 'LIBSECCOMP', 'LIBCAPNG'])
  await fetchPinned(v[`${key}_URL`], v[`${key}_SHA256`]);

for (const patch of [
  'qemu-sealed-roms.patch',
  'virtiofsd-connected-fd.patch',
  'virtiofsd-confined-chroot.patch',
  'vhost-user-backend-connected-fd.patch',
])
  await Bun.write(`${sources}/${patch}`, Bun.file(`${here}/${patch}`));
await buildContainer(out, sources, v);
const run = async (step: string, cmd: string[]): Promise<void> => {
  console.log(`==> ${step}`);
  const result = await exec(cmd);
  if (result.status) throw new Error(`engine build failed at: ${step} (exit ${result.status})`);
};

// virtiofsd: libseccomp and libcap-ng are built here from their pinned archives and linked statically (their
// crates link dynamically unless told), and the proc-macro crates need the host triple, so the static target
// is given explicitly.
const name = `nestlet-engine-virtiofsd-${process.pid}`;
const pkgs = ['rust', 'cargo', 'gperf'];
const crateArchive = `virtiofsd-${v.VIRTIOFSD_VERSION}.crate`;
const dir = `/work/virtiofsd-${v.VIRTIOFSD_VERSION}`;
const target = 'x86_64-alpine-linux-musl';
const binary = `${dir}/target/${target}/release/virtiofsd`;
const env = {
  CARGO_HOME: '/work/cargo',
  SOURCE_DATE_EPOCH: epoch,
  RUSTFLAGS: '-C target-feature=+crt-static --remap-path-prefix=/work=/build',
  CARGO_PROFILE_RELEASE_STRIP: 'symbols',
  LIBSECCOMP_LINK_TYPE: 'static',
  LIBSECCOMP_LIB_PATH: '/usr/local/lib',
  LIBCAPNG_LINK_TYPE: 'static',
  LIBCAPNG_LIB_PATH: '/usr/local/lib',
};
const dx = (cmd: string[], cwd = '/') => [
  'docker',
  'exec',
  '-w',
  cwd,
  ...Object.entries(env).flatMap(([k, val]) => ['-e', `${k}=${val}`]),
  name,
  ...cmd,
];
const read = async (cmd: string[]): Promise<string> => {
  const result = await exec(dx(cmd), { stdout: 'pipe', stderr: 'pipe' });
  if (result.status) throw new Error(`${cmd[0]} failed: ${result.stderr.trim()}`);
  return result.stdout.trimEnd();
};
try {
  await run('virtiofsd container', [
    'docker',
    'run',
    '-d',
    '--rm',
    '--name',
    name,
    '-v',
    `${sources}:/src`,
    '-v',
    `${out}:/out`,
    v.ALPINE_IMAGE,
    'sleep',
    'infinity',
  ]);
  await run(
    'virtiofsd packages',
    dx([
      'apk',
      'add',
      '--no-cache',
      'build-base',
      'linux-headers',
      'pkgconf',
      'tar',
      'patch',
      'binutils',
      'file',
      'rust',
      'cargo',
      'gperf',
    ]),
  );
  for (const [lib, extra] of [
    ['libseccomp', ['--disable-python']],
    ['libcap-ng', ['--without-python', '--without-python3']],
  ]) {
    const key = lib.replace('-', '').toUpperCase();
    const base = `${lib}-${v[`${key}_VERSION`]}`;
    await run(
      `${lib} unpack`,
      dx(['sh', '-c', 'mkdir -p /work && tar -xzf "$0" -C /work', `/src/${base}.tar.gz`]),
    );
    await run(
      `${lib} build`,
      dx(
        ['./configure', '--prefix=/usr/local', '--disable-shared', '--enable-static', ...extra],
        `/work/${base}`,
      ),
    );
    await run(`${lib} install`, dx(['make', '-j4', 'install'], `/work/${base}`));
  }
  await run(
    'virtiofsd unpack',
    dx(['sh', '-c', 'mkdir -p /work && tar -xzf "$0" -C /work', `/src/${crateArchive}`]),
  );
  await run('virtiofsd dependencies (Cargo.lock)', dx(['cargo', 'fetch', '--locked'], dir));
  const [registryIndex] = (await read(['ls', '/work/cargo/registry/src'])).split('\n');
  const backend = '/work/vhost-user-backend-0.24.1';
  await run(
    'copy vhost-user-backend source',
    dx(['cp', '-a', `/work/cargo/registry/src/${registryIndex}/vhost-user-backend-0.24.1`, backend]),
  );
  await run('patch vhost-user-backend', dx(['patch', '-p1', '-i', '/src/vhost-user-backend-connected-fd.patch'], backend));
  await run('patch virtiofsd', dx(['patch', '-p1', '-i', '/src/virtiofsd-connected-fd.patch'], dir));
  await run('patch virtiofsd confined chroot', dx(['patch', '-p1', '-i', '/src/virtiofsd-confined-chroot.patch'], dir));
  await run(
    'select patched vhost-user-backend',
    dx(['sh', '-c', `printf '\\n[patch.crates-io]\\nvhost-user-backend = { path = "${backend}" }\\n' >> Cargo.toml`], dir),
  );
  await run('lock patched dependency', dx(['cargo', 'update', '--offline', '-p', 'vhost-user-backend'], dir));
  await run('save patched lockfile', dx(['cp', 'Cargo.lock', `/src/virtiofsd-${v.VIRTIOFSD_VERSION}-patched.Cargo.lock`], dir));
  await run(
    'virtiofsd build',
    dx(['cargo', 'build', '--release', '--locked', '--offline', '--target', target], dir),
  );
  await run('virtiofsd binary', dx(['cp', binary, '/out/bin/virtiofsd']));

  // Fully static: no interpreter and no shared library, whatever `file` calls a static PIE.
  console.log('==> virtiofsd is static');
  const dynamic = await read(['readelf', '-d', '-l', binary]);
  if (/\(NEEDED\)|INTERP/.test(dynamic)) throw new Error('virtiofsd is not static');

  // The exact crates the binary was built from, as sources: a reproducible tar of the .crate archives.
  const registry = '/work/cargo/registry';
  const [index] = (await read(['ls', `${registry}/cache`])).split('\n');
  await run(
    'virtiofsd dependency sources',
    dx([
      'tar',
      '--sort=name',
      `--mtime=@${epoch}`,
      '--owner=0',
      '--group=0',
      '--numeric-owner',
      '--format=gnu',
      '-cf',
      `/src/virtiofsd-${v.VIRTIOFSD_VERSION}-crates.tar`,
      '-C',
      `${registry}/cache/${index}`,
      '.',
    ]),
  );

  // Licence texts: virtiofsd's own, then every statically linked crate's licence field and files.
  console.log('==> virtiofsd licences');
  for (const file of ['LICENSE-APACHE', 'LICENSE-BSD-3-Clause'])
    await Bun.write(
      `${out}/notice/virtiofsd-${file}`,
      (await read(['cat', `${dir}/${file}`])) + '\n',
    );
  const crates = (
    await read(['find', `${registry}/src`, '-mindepth', '2', '-maxdepth', '2', '-type', 'd'])
  )
    .split('\n')
    .sort();
  let text = '';
  for (const crate of crates) {
    const license = await read([
      'grep',
      '-m1',
      '-E',
      '^license(-file)? *=',
      `${crate}/Cargo.toml`,
    ]).catch(() => '');
    const files = (
      await read([
        'find',
        crate,
        '-maxdepth',
        '1',
        '-type',
        'f',
        '(',
        '-iname',
        'LICEN[CS]E*',
        '-o',
        '-iname',
        'COPYING*',
        '-o',
        '-iname',
        'NOTICE*',
        ')',
      ])
    )
      .split('\n')
      .filter(Boolean)
      .sort();
    text += `\n${'-'.repeat(78)}\n${crate.slice(crate.lastIndexOf('/') + 1)}  ${license.replace(/\s+/g, ' ')}\n${'-'.repeat(78)}\n`;
    for (const file of files)
      text += `\n[${file.slice(file.lastIndexOf('/') + 1)}]\n${await read(['cat', file])}\n`;
  }
  await Bun.write(`${out}/notice/virtiofsd-crates-licences`, text);

  // Relinking: the exact static libraries linked into virtiofsd, to be swapped for modified ones.
  await run(
    'virtiofsd relink libraries',
    dx([
      'tar',
      '--sort=name',
      `--mtime=@${epoch}`,
      '--owner=0',
      '--group=0',
      '--numeric-owner',
      '--format=gnu',
      '-cf',
      '/src/virtiofsd-relink-libs.tar',
      '-C',
      '/usr/local/lib',
      'libseccomp.a',
      'libcap-ng.a',
    ]),
  );
  for (const [lib, files] of [
    ['libseccomp', ['LICENSE']],
    ['libcap-ng', ['COPYING', 'COPYING.LIB']],
  ] as const)
    for (const file of files)
      await Bun.write(
        `${out}/notice/${lib}-${file}`,
        (await read([
          'cat',
          `/work/${lib}-${v[`${lib.replace('-', '').toUpperCase()}_VERSION`]}/${file}`,
        ])) + '\n',
      );
  // The engine's build recipe, so the build can be repeated and the libraries replaced.
  await run('engine recipe', [
    'tar',
    '--sort=name',
    `--mtime=@${epoch}`,
    '--owner=0',
    '--group=0',
    '--numeric-owner',
    '--format=gnu',
    '-cf',
    `${sources}/nestlet-engine-recipe.tar`,
    '-C',
    `${here}/..`,
    'engine/build.ts',
    'engine/container.ts',
    'engine/qemu-sealed-roms.patch',
    'engine/virtiofsd-connected-fd.patch',
    'engine/virtiofsd-confined-chroot.patch',
    'engine/vhost-user-backend-connected-fd.patch',
    'engine/versions.env',
    'engine/pack.ts',
    'engine/pack-lib.ts',
    'lib',
  ]);

  // The toolchain, for SOURCES.txt (the two libraries are pinned in versions.env).
  let lines = '';
  for (const p of pkgs) {
    const [listed, licence] = await Promise.all([
      read(['apk', 'list', '-I', p]),
      read(['apk', 'info', '-a', p]),
    ]);
    const field = (key: string) => new RegExp(`${key}:\\n(.*)`).exec(licence)?.[1] ?? '';
    lines += `${listed.split('\n')[0]}\n  licence: ${field('license')}\n  source: ${field('webpage')}\n`;
  }
  await Bun.write(`${out}/virtiofsd-packages.txt`, lines);
} finally {
  await exec(['docker', 'rm', '-f', name], { stdout: 'ignore', stderr: 'ignore' });
}
