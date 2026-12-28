// The texts and the tar of the macOS archive, apart from macos-archive.ts so that tests can use them.
import { chmod, ls } from '../lib/fs';
import type { Steps } from '../lib/run';

const epoch = '1765756800';
const gnuTar = [
  'tar', '--sort=name', `--mtime=@${epoch}`, '--owner=0', '--group=0', '--numeric-owner',
  '--mode=u=rwX,go=rX', '--format=gnu',
];

/** A tar whose bytes depend only on the names and contents of `members`. */
export const plainTar = (dir: string, file: string, members: string[]) => [...gnuTar, '-C', dir, '-cf', file, ...members];

/** The archive of `stage`. A `.raw` disk costs its data, not its size, and macOS's tar leaves its holes. */
export async function packStage(steps: Steps, stage: string, tar: string): Promise<void> {
  for (const program of ls(`${stage}/bin`)) await chmod('755', `${stage}/bin/${program}`);
  await steps.run('tar', plainTar(stage, tar, ['--exclude=*.raw', 'README', 'bin', 'share']));
  const disks = [...new Bun.Glob('share/**/*.raw').scanSync({ cwd: stage })].sort();
  // Holes found by content, so they do not depend on the file system. Only the GNU format gives equal
  // bytes: the POSIX one writes the process ID of tar in the name of a sparse file.
  await steps.run('disks', [...gnuTar, '--sparse', '--hole-detection=raw', '-C', stage, '-rf', tar, ...disks]);
}

export const readme = (version: string) => `nestlet ${version} for macOS 13 or later on Apple Silicon.

  bin/nestlet            the CLI
  bin/nestletd           the host it talks to
  bin/nestlet-net        the network of a machine
  bin/nestlet-vz-helper  runs a machine with Virtualization.framework
  bin/mke2fs             makes the disk of an image
  share/nestlet/guest    the Linux guest: kernel, initramfs and empty disks

install.sh puts this directory in ~/.local/share/nestlet/versions/${version} and links nestlet and
nestletd in ~/.local/bin. Keep its files together. Then run \`nestlet daemon install\`.

Licences and sources of the third-party programs: share/licenses/nestlet/NOTICE and SOURCES.txt.
https://github.com/tinfra-dev/nestlet
`;

const release = (version: string) => `https://github.com/tinfra-dev/nestlet/releases/download/v${version}`;
export const sourcesName = (version: string) => `nestlet-${version}-aarch64-macos-sources.tar`;

export function notice(texts: [string, string][]): string {
  const rule = '='.repeat(78);
  return `This archive redistributes the programs below next to nestlet and nestletd (MIT OR Apache-2.0,
see https://github.com/tinfra-dev/nestlet). Each is a separate program; its licence applies to it.
SOURCES.txt says where the exact source of each one is.

  bin/mke2fs                   GPL-2.0 (e2fsprogs), libraries LGPL-2.0 / BSD / MIT
  bin/nestlet-net              Nestlet's program with the Go runtime and Go modules, under their own licences
  share/nestlet/guest/*/kernel GPL-2.0 WITH Linux-syscall-note (Linux)

The licence texts follow.
${texts.map(([title, text]) => `\n${rule}\n${title}\n${rule}\n${text}`).join('')}`;
}

export function sourcesText(
  version: string,
  e2fsprogs: { version: string; url: string; sha256: string },
  linux: { version: string; url: string; sha256: string },
): string {
  return `Sources of the third-party programs of nestlet ${version} for macOS.

bin/mke2fs: e2fsprogs ${e2fsprogs.version}, without changes
  ${e2fsprogs.url.slice(e2fsprogs.url.lastIndexOf('/') + 1)} in ${release(version)}/nestlet-engine-${version}-sources.tar
  from ${e2fsprogs.url}
  sha256 ${e2fsprogs.sha256}
  built by scripts/release/macos-programs.ts

share/nestlet/guest/${version}/kernel: Linux ${linux.version}, without changes
  ${linux.url.slice(linux.url.lastIndexOf('/') + 1)}, its configuration kernel.config and the build scripts in
  ${release(version)}/${sourcesName(version)}
  from ${linux.url}
  sha256 ${linux.sha256}

bin/nestlet-net: helpers/net of the repository at the tag v${version}
  NOTICE names the version of Go and of each module, and helpers/net/go.sum has their checksums.
  Every module is at https://proxy.golang.org/<module>/@v/<version>.zip

The scripts are in https://github.com/tinfra-dev/nestlet at the tag v${version}.
`;
}
