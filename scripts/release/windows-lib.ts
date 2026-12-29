// The texts and the zip of the Windows archive, apart from windows-archive.ts so that tests can use them.
import { qboot } from '../guest/qboot';
import type { Steps } from '../lib/run';

/** What windows.ts builds against, and where its sources go: QEMU, e2fsprogs and PCRE2 are already in the engine's. */
export const libraries = ['GLIB', 'ZLIB', 'LIBFFI', 'PROXY_LIBINTL', 'MINGW_W64'];

const file = (url: string) => url.slice(url.lastIndexOf('/') + 1);
const release = (version: string) => `https://github.com/tinfra-dev/nestlet/releases/download/v${version}`;
export const archiveName = (version: string) => `nestlet-${version}-x86_64-windows.zip`;
export const sourcesName = (version: string) => `nestlet-${version}-x86_64-windows-sources.tar`;

// Names in order, one date and one mode, so equal files give equal bytes.
const zip = `
import os, sys, zipfile
stage, out = sys.argv[1:]
names = sorted(os.path.relpath(os.path.join(d, f), stage) for d, _, files in os.walk(stage) for f in files)
with zipfile.ZipFile(out, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
    for name in names:
        info = zipfile.ZipInfo(name, (2025, 12, 15, 0, 0, 0))
        info.external_attr = 0o100644 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        with open(os.path.join(stage, name), 'rb') as f:
            archive.writestr(info, f.read())
`;
export const packZip = (steps: Steps, stage: string, out: string) => steps.run('zip', ['python3', '-c', zip, stage, out]);

export const readme = (version: string) => `nestlet ${version} for Windows on x86-64.

  bin/nestlet.exe             the CLI
  bin/nestletd.exe            the host it talks to
  bin/nestlet-signin.exe      starts the host when you sign in, without a window
  bin/nestlet-net.exe         the network of a machine
  bin/qemu-system-x86_64.exe  runs a machine with the Windows Hypervisor Platform
  bin/qemu-img.exe            makes and copies disks
  bin/mke2fs.exe              makes the disk of an image
  share/qemu                  the firmware that QEMU gives a machine
  share/nestlet/guest         the Linux guest: kernel, initramfs, empty disks and qboot

install.ps1 puts this directory in %LOCALAPPDATA%\\nestlet\\versions\\${version} and its programs on your PATH.
Keep its files together. Then run \`nestlet daemon install\`.

Licences and sources of the third-party programs: share/licenses/nestlet/NOTICE and SOURCES.txt.
https://github.com/tinfra-dev/nestlet
`;

export function notice(texts: [string, string][]): string {
  const rule = '='.repeat(78);
  return `This archive redistributes the programs below next to nestlet and nestletd (MIT OR Apache-2.0,
see https://github.com/tinfra-dev/nestlet). Each is a separate program; its licence applies to it.
SOURCES.txt says where the exact source of each one is.

  bin/qemu-system-x86_64.exe,  GPL-2.0 (QEMU); inside: GLib and proxy-libintl (LGPL), PCRE2 (BSD),
  bin/qemu-img.exe             zlib, and the runtime of MinGW-w64
  share/qemu                   GPL-2.0 or LGPL (the firmware that QEMU distributes)
  bin/mke2fs.exe               GPL-2.0 (e2fsprogs), libraries LGPL-2.0 / BSD / MIT, and the runtime of MinGW-w64
  bin/nestlet-net.exe          Nestlet's program with the Go runtime and Go modules, under their own licences
  share/nestlet/guest/*/kernel GPL-2.0 WITH Linux-syscall-note (Linux)
  share/nestlet/guest/*/qboot.rom  GPL-2.0 (qboot), parts MIT

The licence texts follow.
${texts.map(([title, text]) => `\n${rule}\n${title}\n${rule}\n${text}`).join('')}`;
}

export function sourcesText(
  version: string,
  v: Record<string, string>,
  packages: string,
  linux: { version: string; url: string; sha256: string },
): string {
  const pinned = (key: string) => `  ${file(v[`${key}_URL`])}\n    from ${v[`${key}_URL`]}\n    sha256 ${v[`${key}_SHA256`]}`;
  return `Sources of the third-party programs of nestlet ${version} for Windows.

bin/qemu-system-x86_64.exe, bin/qemu-img.exe and share/qemu: QEMU ${v.QEMU_VERSION}, without changes
bin/mke2fs.exe: e2fsprogs ${v.E2FSPROGS_VERSION}, with e2fsprogs-windows.patch
In ${release(version)}/nestlet-engine-${version}-sources.tar
${['QEMU', 'E2FSPROGS', 'PCRE2'].map(pinned).join('\n')}

What those programs are built with, that patch, scripts/engine/windows.ts, which builds them, and the sources of
the kernel and qboot are in ${release(version)}/${sourcesName(version)}
${libraries.map(pinned).join('\n')}

They are built in ${v.ALPINE_IMAGE} with these packages, whose runtime they carry:
${packages.trim().replace(/^/gm, '  ')}

share/nestlet/guest/${version}/kernel: Linux ${linux.version}, without changes, configured with kernel.config
  ${file(linux.url)}
    from ${linux.url}
    sha256 ${linux.sha256}

share/nestlet/guest/${version}/qboot.rom: qboot, without changes, built by scripts/guest/
  ${qboot.name}
    from ${qboot.url}
    sha256 ${qboot.sha256}

bin/nestlet-net.exe: helpers/net of the repository at the tag v${version}
  NOTICE names the version of Go and of each module, and helpers/net/go.sum has their checksums.
  Every module is at https://proxy.golang.org/<module>/@v/<version>.zip

The scripts are in https://github.com/tinfra-dev/nestlet at the tag v${version}.
`;
}
