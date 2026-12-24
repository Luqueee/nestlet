// Builds the engine's static programs and notices inside the pinned Alpine image.
import { sha256File } from '../lib/hash';
import { exec } from '../lib/run';

/** Downloads `url` into `sources` unless it is there, and refuses any other content. */
export async function fetchPinned(sources: string, url: string, sha256: string): Promise<void> {
  const file = `${sources}/${url.slice(url.lastIndexOf('/') + 1)}`;
  if (!(await Bun.file(file).exists())) {
    const { status } = await exec(['curl', '-fsSL', '--retry', '3', '-o', file, url]);
    if (status) throw new Error(`${url} could not be downloaded`);
  }
  if ((await sha256File(file)) !== sha256)
    throw new Error(`${file} does not match its pinned SHA-256`);
}

export interface Container {
  run(label: string, cmd: string[], cwd?: string): Promise<void>;
  read(cmd: string[]): Promise<string>;
  unpack(archive: string): Promise<void>;
  copy(from: string, to: string): Promise<void>;
}

/** Runs `body` in a container of the pinned image, with the archives in /src and its results in /out. */
export async function inContainer(
  out: string,
  sources: string,
  v: Record<string, string>,
  body: (container: Container) => Promise<void>,
): Promise<void> {
  const name = `nestlet-engine-build-${process.pid}`;
  const env = [
    '-e',
    `SOURCE_DATE_EPOCH=${Bun.env.SOURCE_DATE_EPOCH ?? '1767225600'}`,
    '-e',
    'PKG_CONFIG_PATH=/usr/local/lib/pkgconfig',
    '-e',
    'LIBRARY_PATH=/usr/local/lib',
  ];
  const dx = (cmd: string[], cwd = '/') => ['docker', 'exec', '-w', cwd, ...env, name, ...cmd];
  const run = async (label: string, cmd: string[], cwd?: string) => {
    console.log(`==> ${label}`);
    const result = await exec(dx(cmd, cwd));
    if (result.status) throw new Error(`${label} failed (exit ${result.status})`);
  };
  const read = async (cmd: string[]) => {
    const result = await exec(dx(cmd), { stdout: 'pipe', stderr: 'pipe' });
    if (result.status) throw new Error(`${cmd[0]} failed: ${result.stderr.trim()}`);
    return result.stdout.trimEnd();
  };
  const unpack = (archive: string) =>
    run(`unpack ${archive}`, ['tar', '-xf', `/src/${archive}`, '-C', '/work']);
  const copy = (from: string, to: string) => run(`copy ${to}`, ['cp', from, to]);
  const started = await exec([
    'docker',
    'run',
    '-d',
    '--rm',
    '--name',
    name,
    '-v',
    `${sources}:/src:ro`,
    '-v',
    `${out}:/out`,
    v.ALPINE_IMAGE,
    'sleep',
    'infinity',
  ]);
  if (started.status) throw new Error(`engine container failed (exit ${started.status})`);
  try {
    await body({ run, read, unpack, copy });
  } finally {
    await exec(['docker', 'rm', '-f', name], { stdout: 'ignore', stderr: 'ignore' });
  }
}

export async function buildContainer(
  out: string,
  sources: string,
  v: Record<string, string>,
): Promise<void> {
  const jobs = Bun.env.ENGINE_JOBS ?? '4';
  await inContainer(out, sources, v, async ({ run, read, unpack, copy }) => {
    await run('engine packages', [
      'apk',
      'add',
      '--no-cache',
      'bash',
      'coreutils',
      'build-base',
      'patch',
      'linux-headers',
      'python3',
      'py3-setuptools',
      'meson',
      'ninja',
      'flex',
      'bison',
      'perl',
      'pkgconf',
      'file',
      'glib-dev',
      'glib-static',
      'pcre2-dev',
      'zlib-dev',
      'zlib-static',
      'libffi-dev',
      'util-linux-dev',
      'util-linux-static',
      'gettext-static',
      'ovmf',
    ]);
    await run('engine directories', [
      'mkdir',
      '-p',
      '/work',
      '/out/bin',
      '/out/firmware',
      '/out/share/qemu',
      '/out/notice',
    ]);

    const pcre = `/work/pcre2-${v.PCRE2_VERSION}`;
    await unpack(`pcre2-${v.PCRE2_VERSION}.tar.bz2`);
    await run(
      'pcre2 configure',
      ['./configure', '--prefix=/usr/local', '--disable-shared', '--enable-static'],
      pcre,
    );
    await run('pcre2 install', ['make', `-j${jobs}`, 'install'], pcre);

    const qemu = `/work/qemu-${v.QEMU_VERSION}`;
    await unpack(`qemu-${v.QEMU_VERSION}.tar.xz`);
    await run('QEMU sealed ROM patch', ['patch', '-p1', '-i', '/src/qemu-sealed-roms.patch'], qemu);
    await run('QEMU build directory', ['mkdir', '/work/qemu-build']);
    await run(
      'QEMU configure',
      [
        `${qemu}/configure`,
        '--static',
        '--target-list=x86_64-softmmu',
        '--without-default-features',
        '--enable-system',
        '--enable-tools',
        '--enable-kvm',
        '--enable-vhost-user',
        '--disable-tcg',
        '--enable-strip',
        '--disable-fdt',
        '--disable-docs',
        '--disable-user',
        '--disable-guest-agent',
        '--disable-werror',
        '--prefix=/usr',
      ],
      '/work/qemu-build',
    );
    await run(
      'QEMU build',
      ['make', `-j${jobs}`, 'qemu-system-x86_64', 'qemu-img'],
      '/work/qemu-build',
    );
    for (const program of ['qemu-system-x86_64', 'qemu-img'])
      await copy(`/work/qemu-build/${program}`, `/out/bin/${program}`);

    const passt = `/work/passt-${v.PASST_VERSION}`;
    await unpack(`passt-${v.PASST_VERSION}.tar.gz`);
    await run(
      'passt build',
      ['make', `-j${jobs}`, 'passt', 'CFLAGS=-O2 -static', 'LDFLAGS=-static'],
      passt,
    );
    await copy(`${passt}/passt`, '/out/bin/passt');

    const e2fs = `/work/e2fsprogs-${v.E2FSPROGS_VERSION}`;
    await unpack(`e2fsprogs-${v.E2FSPROGS_VERSION}.tar.xz`);
    await run(
      'e2fsprogs configure',
      [
        './configure',
        '--disable-nls',
        '--disable-fuse2fs',
        '--disable-uuidd',
        '--disable-defrag',
        'LDFLAGS=-static',
      ],
      e2fs,
    );
    await run('e2fsprogs build', ['make', `-j${jobs}`], e2fs);
    await copy(`${e2fs}/misc/mke2fs`, '/out/bin/mke2fs');
    await copy(`${e2fs}/debugfs/debugfs`, '/out/bin/debugfs');
    for (const rom of ['bios-256k.bin', 'kvmvapic.bin', 'linuxboot_dma.bin', 'efi-virtio.rom'])
      await copy(`${qemu}/pc-bios/${rom}`, `/out/share/qemu/${rom}`);
    for (const file of ['OVMF_CODE.fd', 'OVMF_VARS.fd']) {
      const found = (await read(['find', '/usr/share', '-name', file])).split('\n')[0];
      if (!found) throw new Error(`${file} not found in the ovmf package`);
      await copy(found, `/out/firmware/${file}`);
    }
    await Bun.write(`${out}/ovmf.version`, `${await read(['apk', 'info', '-v', 'ovmf'])}\n`);
    for (const [from, to] of [
      [`${qemu}/COPYING`, 'qemu-COPYING'],
      [`${qemu}/COPYING.LIB`, 'qemu-COPYING.LIB'],
      [`${qemu}/LICENSE`, 'qemu-LICENSE'],
      [`${passt}/LICENSES/GPL-2.0-or-later.txt`, 'passt-GPL-2.0-or-later'],
      [`${passt}/LICENSES/BSD-3-Clause.txt`, 'passt-BSD-3-Clause'],
      [`${e2fs}/NOTICE`, 'e2fsprogs-NOTICE'],
      [`${pcre}/LICENCE.md`, 'pcre2-LICENCE.md'],
    ])
      await copy(from, `/out/notice/${to}`);

    const packages = ['glib', 'zlib', 'util-linux-dev', 'gettext-dev', 'musl', 'ovmf'];
    let listed = `alpine ${await read(['cat', '/etc/alpine-release'])}\n`;
    let licenses = '';
    let urls = '';
    for (const pkg of packages) {
      listed += `${(await read(['apk', 'list', '-I', pkg])).split('\n')[0]}\n`;
      const info = await read(['apk', 'info', '-a', pkg]);
      licenses += `${pkg}: ${/license:\n(.*)/.exec(info)?.[1] ?? ''}\n`;
      urls += `${pkg}: ${/webpage:\n(.*)/.exec(info)?.[1] ?? ''}\n`;
    }
    await Bun.write(`${out}/packages.txt`, listed);
    await Bun.write(`${out}/package-licenses.txt`, licenses);
    await Bun.write(`${out}/package-urls.txt`, urls);
    for (const program of ['qemu-system-x86_64', 'qemu-img', 'passt', 'mke2fs', 'debugfs']) {
      const description = await read(['file', `/out/bin/${program}`]);
      if (!/statically linked|static-pie linked/.test(description))
        throw new Error(`${program} is not static`);
    }
  });
}
