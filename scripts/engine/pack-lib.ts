import { readdir } from 'node:fs/promises';
import { join } from 'node:path';
import { qboot } from '../guest/qboot';
import { sha256File } from '../lib/hash';

/** Hash every regular file in the staged engine; links and special files are not portable assets. */
export async function engineManifest(dir: string, version: string): Promise<string> {
  const paths: string[] = [];
  async function visit(relative: string): Promise<void> {
    for (const entry of await readdir(join(dir, relative), { withFileTypes: true })) {
      const path = relative ? `${relative}/${entry.name}` : entry.name;
      if (entry.isSymbolicLink()) throw new Error(`engine contains a symlink: ${path}`);
      if (entry.isDirectory()) await visit(path);
      else if (!entry.isFile()) throw new Error(`engine contains a non-regular file: ${path}`);
      else if (path !== 'MANIFEST.json') paths.push(path);
    }
  }
  await visit('');
  paths.sort();
  const files: Record<string, string> = {};
  for (const path of paths) files[path] = await sha256File(join(dir, path));
  return JSON.stringify({ version, platform: 'linux-x86_64', files }, null, 2) + '\n';
}

/** KEY=VALUE lines of scripts/engine/versions.env. */
export function parseVersions(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split('\n')) {
    const m = /^([A-Z0-9_]+)=(\S+)$/.exec(line);
    if (m) out[m[1]] = m[2];
  }
  return out;
}

const NOTICE_HEADER = `This engine redistributes the programs below next to nestletd (MIT OR Apache-2.0,
see https://github.com/tinfra-dev/nestlet). Each is a separate program; its licence applies to it.
The exact source of every one is in nestlet-engine-<version>-sources.tar of the same release,
and SOURCES.txt names the versions and checksums.

  qemu-system-x86_64, qemu-img   GPL-2.0-or-later (QEMU ${'{QEMU}'}), parts LGPL-2.1-or-later and MIT/BSD;
                                 QEMU's embedded sealed-ROM patch is included in the sources archive
  passt                          GPL-2.0-or-later, BSD-3-Clause
  virtiofsd                      Apache-2.0 AND BSD-3-Clause (virtiofsd ${'{VIRTIOFSD}'}), its Rust crates under
                                 their own licences (virtiofsd-crates-licences below); connected-fd
                                 and confined-chroot patches are in the sources archive
  mkfs.ext4 (mke2fs), debugfs    GPL-2.0 (e2fsprogs ${'{E2FS}'}), libraries LGPL-2.0 / BSD / MIT
  OVMF firmware                  BSD-2-Clause-Patent and others (edk2, see SOURCES.txt)
  guest/qboot.rom                GPL-2.0 (qboot), parts MIT
  lib/nestlet.node              Nestlet's native addon and its Rust dependencies (licences below)
  statically linked into QEMU    glib (LGPL-2.1-or-later), PCRE2 (BSD-3-Clause), zlib (zlib),
                                 musl (MIT), util-linux libraries and gettext's libintl (see SOURCES.txt)

The licence texts follow.
`;

export function notice(versions: Record<string, string>, texts: [string, string][]): string {
  const header = NOTICE_HEADER.replace('{QEMU}', versions.QEMU_VERSION).replace('{E2FS}', versions.E2FSPROGS_VERSION).replace('{VIRTIOFSD}', versions.VIRTIOFSD_VERSION);
  return header + texts.map(([title, text]) => `\n${'='.repeat(78)}\n${title}\n${'='.repeat(78)}\n${text}`).join('');
}

export function sourcesText(version: string, versions: Record<string, string>, extra: string): string {
  const lines = [`Sources of the programs in this engine (nestlet ${version}). Every archive is in`, `nestlet-engine-${version}-sources.tar of the same release, and its SHA-256 is pinned in the build.`, ''];
  for (const key of ['QEMU', 'PASST', 'E2FSPROGS', 'PCRE2', 'VIRTIOFSD', 'LIBSECCOMP', 'LIBCAPNG'])
    lines.push(`${key.toLowerCase()} ${versions[`${key}_VERSION`]}\n  ${versions[`${key}_URL`]}\n  sha256 ${versions[`${key}_SHA256`]}`);
  lines.push(`  its Rust dependencies, pinned by Cargo.lock: virtiofsd-${versions.VIRTIOFSD_VERSION}-crates.tar in the sources`);
  lines.push('', 'guest/qboot.rom: qboot, without changes, built by scripts/guest/ (in the sources, with scripts/lib/)',
    `  ${qboot.name}`, `  from ${qboot.url}`, `  sha256 ${qboot.sha256}`);
  lines.push('', 'Relinking virtiofsd with a modified libseccomp or libcap-ng: both are built from the archives above by',
    'scripts/engine/build.ts (nestlet-engine-recipe.tar in the sources), and the exact libseccomp.a and libcap-ng.a',
    'linked are in virtiofsd-relink-libs.tar. Follow that recipe to unpack dependencies and apply the connected-fd',
    'patches, substituting the modified static libraries when it links virtiofsd.');
  lines.push('', 'virtiofsd-connected-fd.patch and vhost-user-backend-connected-fd.patch add an already-connected',
    'Unix stream option for embedded use; ordinary listeners are unchanged. build.ts applies both patches,',
    'selects the patched vhost-user-backend crate, and records the resulting patched Cargo.lock in the sources.',
    'To update either dependency, reapply the patches and test connected and ordinary listener operation.');
  lines.push('', 'virtiofsd-confined-chroot.patch enables a pre-isolated anonymous-storage chroot without',
    'reopening paths; it is selected explicitly and does not change ordinary daemon operation. When updating',
    'virtiofsd, reapply the patch and test anonymous storage confinement and ordinary namespace shares.');
  lines.push('', 'The native addon is built from crates/nestlet-node and crates/nestlet-ffi at this release tag.',
    'Cargo.lock in this archive pins its Rust dependencies; their licence texts and upstream repositories are in NOTICE.');
  lines.push('', 'QEMU includes qemu-sealed-roms.patch from the sources archive. It adds an embedded-only sealed',
    'descriptor map to avoid reopening firmware from a mutable directory; ordinary -L remains unchanged.',
    'To update QEMU, apply the patch to its pinned source and run the real sealed-ROM and ordinary launch tests.',
    `Built in the image ${versions.ALPINE_IMAGE} with the recipe in scripts/engine/ of the repository at the tag of this release.`);
  lines.push('', 'Statically linked from the distribution packages of that image (sources: Alpine aports at the matching');
  lines.push('release, https://gitlab.alpinelinux.org/alpine/aports, and the upstream archives their APKBUILDs name):', '', extra.trim());
  return lines.join('\n') + '\n';
}
