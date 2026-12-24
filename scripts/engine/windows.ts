// Builds QEMU, qemu-img and mke2fs for Windows in the pinned Alpine image, with its MinGW-w64.
// Usage: bun scripts/engine/windows.ts OUT_DIR [SOURCES_DIR]
// OUT_DIR gets bin/, share/qemu/, notice/ and packages.txt; SOURCES_DIR caches the source archives, like
// build.ts. The programs carry their libraries, so they need no DLL besides those of Windows, and they
// have no graphical or text interface: a Windows without desktop runs them.
import { mkdirp } from '../lib/fs';
import { fail, requireTools } from '../lib/tools';
import { fetchPinned, inContainer } from './container';
import { parseVersions } from './pack-lib';

const here = import.meta.dir;
const abs = (p: string) => (p.startsWith('/') ? p : `${process.cwd()}/${p}`);
const out = abs(Bun.argv[2] ?? fail('Usage: bun scripts/engine/windows.ts OUT_DIR [SOURCES_DIR]', 2));
const sources = abs(Bun.argv[3] ?? `${out}/../sources`);
const v = parseVersions(await Bun.file(`${here}/versions.env`).text());

requireTools(['docker', 'curl']);
await mkdirp(out);
await mkdirp(sources);
for (const key of ['QEMU', 'E2FSPROGS', 'PCRE2', 'GLIB', 'ZLIB', 'LIBFFI', 'PROXY_LIBINTL', 'MINGW_W64'])
  await fetchPinned(sources, v[`${key}_URL`], v[`${key}_SHA256`]);
const patch = 'e2fsprogs-windows.patch';
await Bun.write(`${sources}/${patch}`, Bun.file(`${here}/${patch}`));

const host = 'x86_64-w64-mingw32';
const prefix = `/usr/${host}`;
const cross = `[binaries]
c = '${host}-gcc'
cpp = '${host}-g++'
ar = '${host}-ar'
strip = '${host}-strip'
windres = '${host}-windres'
pkg-config = '/work/pkg-config'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
`;
// The libraries are static, so what they need must be named too.
const pkgConfig = `#!/bin/sh
PKG_CONFIG_LIBDIR=${prefix}/lib/pkgconfig exec pkgconf --static "$@"
`;
const zlibPc = `Name: zlib
Description: zlib
Version: ${v.ZLIB_VERSION}
Libs: -L${prefix}/lib -lz
Cflags: -I${prefix}/include
`;

await inContainer(out, sources, v, async ({ run, read, unpack, copy }) => {
  const jobs = `-j${Bun.env.ENGINE_JOBS ?? '4'}`;
  const write = (file: string, text: string) =>
    run(`write ${file}`, ['sh', '-c', 'printf %s "$1" > "$0"', file, text]);
  const autotools = async (name: string, options: string[]) => {
    await run(
      `${name} configure`,
      ['./configure', `--host=${host}`, `--prefix=${prefix}`, '--disable-shared', '--enable-static', ...options],
      `/work/${name}`,
    );
    await run(`${name} install`, ['make', jobs, 'install'], `/work/${name}`);
  };
  await run('packages', [
    'apk', 'add', '--no-cache', 'bash', 'coreutils', 'build-base', 'patch', 'linux-headers', 'python3',
    'py3-setuptools', 'py3-packaging', 'meson', 'ninja', 'flex', 'bison', 'perl', 'pkgconf', 'glib-dev',
    'mingw-w64-gcc',
  ]);
  await run('directories', ['mkdir', '-p', '/work', `${prefix}/lib/pkgconfig`, '/out/bin', '/out/share/qemu', '/out/notice']);
  await write('/work/cross', cross);
  await write('/work/pkg-config', pkgConfig);
  await run('pkg-config', ['chmod', '755', '/work/pkg-config']);

  const mingw = `/work/mingw-w64-v${v.MINGW_W64_VERSION}`;
  await unpack(`mingw-w64-v${v.MINGW_W64_VERSION}.tar.bz2`);
  await run('hypervisor headers', [
    'sh', '-c', `cp ${mingw}/mingw-w64-headers/include/winhv*.h ${prefix}/include/`,
  ]);

  const zlib = `/work/zlib-${v.ZLIB_VERSION}`;
  await unpack(`zlib-${v.ZLIB_VERSION}.tar.xz`);
  await run('zlib', ['make', '-f', 'win32/Makefile.gcc', `PREFIX=${host}-`, 'libz.a'], zlib);
  await run('zlib install', ['sh', '-c', `cp libz.a ${prefix}/lib/ && cp zlib.h zconf.h ${prefix}/include/`], zlib);
  await write(`${prefix}/lib/pkgconfig/zlib.pc`, zlibPc);
  const pcre = `pcre2-${v.PCRE2_VERSION}`;
  await unpack(`${pcre}.tar.bz2`);
  await autotools(pcre, []);
  // Only glib's build wants it: nothing of it ends in QEMU.
  await unpack(`libffi-${v.LIBFFI_VERSION}.tar.gz`);
  await autotools(`libffi-${v.LIBFFI_VERSION}`, ['--disable-docs']);

  const glib = `/work/glib-${v.GLIB_VERSION}`;
  const intl = `/work/proxy-libintl-${v.PROXY_LIBINTL_VERSION}`;
  await unpack(`glib-${v.GLIB_VERSION}.tar.xz`);
  await unpack(`proxy-libintl-${v.PROXY_LIBINTL_VERSION}.tar.gz`);
  await copy(`${intl}/COPYING`, '/out/notice/proxy-libintl-COPYING');
  await run('glib subproject', ['mv', intl, `${glib}/subprojects/proxy-libintl`]);
  await run(
    'glib configure',
    [
      'meson', 'setup', '/work/glib-build', '--cross-file', '/work/cross', `--prefix=${prefix}`, '--libdir=lib',
      '--default-library=static', '--buildtype=release', '--wrap-mode=nodownload', '-Dtests=false',
      '-Dintrospection=disabled', '-Dman-pages=disabled', '-Ddocumentation=false', '-Dnls=disabled',
    ],
    glib,
  );
  await run('glib install', ['ninja', jobs, '-C', '/work/glib-build', 'install']);

  const qemu = `/work/qemu-${v.QEMU_VERSION}`;
  await unpack(`qemu-${v.QEMU_VERSION}.tar.xz`);
  await run('QEMU build directory', ['mkdir', '/work/qemu-build']);
  await run(
    'QEMU configure',
    [
      'env', 'PKG_CONFIG=/work/pkg-config', `${qemu}/configure`, `--cross-prefix=${host}-`, '--static',
      '--target-list=x86_64-softmmu', '--without-default-features', '--enable-system', '--enable-tools',
      '--enable-whpx', '--disable-tcg', '--disable-fdt', '--disable-docs', '--disable-guest-agent',
      '--disable-werror',
    ],
    '/work/qemu-build',
  );
  await run('QEMU build', ['make', jobs, 'qemu-system-x86_64.exe', 'qemu-img.exe'], '/work/qemu-build');
  for (const program of ['qemu-system-x86_64.exe', 'qemu-img.exe'])
    await copy(`/work/qemu-build/${program}`, `/out/bin/${program}`);
  for (const rom of ['bios-256k.bin', 'kvmvapic.bin', 'linuxboot_dma.bin', 'efi-virtio.rom'])
    await copy(`${qemu}/pc-bios/${rom}`, `/out/share/qemu/${rom}`);

  const e2fs = `/work/e2fsprogs-${v.E2FSPROGS_VERSION}`;
  await unpack(`e2fsprogs-${v.E2FSPROGS_VERSION}.tar.xz`);
  await run('e2fsprogs patch', ['patch', '-p1', '-i', `/src/${patch}`], e2fs);
  await run(
    'e2fsprogs configure',
    ['./configure', `--host=${host}`, '--disable-nls', '--disable-fuse2fs', '--disable-uuidd', '--disable-defrag', 'LDFLAGS=-static'],
    e2fs,
  );
  // Its other programs and lib/ss, their command line, do not compile for Windows.
  await run('e2fsprogs tools', ['make', '-C', 'util', 'subst'], e2fs);
  for (const lib of ['et', 'uuid', 'blkid', 'ext2fs', 'e2p', 'support'])
    await run(`e2fsprogs lib${lib}`, ['make', jobs, '-C', `lib/${lib}`, 'all'], e2fs);
  await run('mke2fs', ['make', '-C', 'misc', 'mke2fs'], e2fs);
  await copy(`${e2fs}/misc/mke2fs.exe`, '/out/bin/mke2fs.exe');

  for (const program of ['qemu-system-x86_64.exe', 'qemu-img.exe', 'mke2fs.exe']) {
    await run(`strip ${program}`, [`${host}-strip`, `/out/bin/${program}`]);
    const imports = await read([`${host}-objdump`, '-p', `/out/bin/${program}`]);
    const dlls = [...imports.matchAll(/DLL Name: (\S+)/g)].map((m) => m[1].toLowerCase());
    // What every Windows has, also one without desktop.
    const strange = dlls.filter((dll) => !/^(api-ms-win-.*|advapi32|kernel32|ole32|shell32|user32|winmm|ws2_32)(\.dll)$/.test(dll));
    if (!dlls.length || strange.length) throw new Error(`${program} needs ${strange.join(', ') || 'no DLL at all'}`);
  }

  for (const [from, to] of [
    [`${qemu}/COPYING`, 'qemu-COPYING'],
    [`${qemu}/COPYING.LIB`, 'qemu-COPYING.LIB'],
    [`${qemu}/LICENSE`, 'qemu-LICENSE'],
    [`${e2fs}/NOTICE`, 'e2fsprogs-NOTICE'],
    [`/work/${pcre}/LICENCE.md`, 'pcre2-LICENCE.md'],
    [`${glib}/COPYING`, 'glib-COPYING'],
    [`${zlib}/LICENSE`, 'zlib-LICENSE'],
    [`${mingw}/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt`, 'mingw-w64-runtime-COPYING'],
    [`${mingw}/mingw-w64-libraries/winpthreads/COPYING`, 'winpthreads-COPYING'],
  ])
    await copy(from, `/out/notice/${to}`);
  let listed = `alpine ${await read(['cat', '/etc/alpine-release'])}\n`;
  for (const pkg of ['mingw-w64-gcc', 'mingw-w64-crt', 'mingw-w64-winpthreads'])
    listed += `${(await read(['apk', 'list', '-I', pkg])).split('\n')[0]}\n`;
  await Bun.write(`${out}/packages.txt`, listed);
});
