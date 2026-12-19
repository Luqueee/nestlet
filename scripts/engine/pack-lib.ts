// The text of the engine's NOTICE and SOURCES.txt, without I/O so it is testable.

/** KEY=VALUE lines of scripts/engine/versions.env. */
export function parseVersions(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of text.split('\n')) {
    const m = /^([A-Z0-9_]+)=(\S+)$/.exec(line);
    if (m) out[m[1]] = m[2];
  }
  return out;
}

const NOTICE_HEADER = `This engine redistributes the programs below next to nestlet-host (MIT OR Apache-2.0,
see https://github.com/Luqueee/nestlet). Each is a separate program; its licence applies to it.
The exact source of every one is in nestlet-engine-<version>-sources.tar of the same release,
and SOURCES.txt names the versions and checksums.

  qemu-system-x86_64, qemu-img   GPL-2.0-or-later (QEMU ${'{QEMU}'}), parts LGPL-2.1-or-later and MIT/BSD
  passt                          GPL-2.0-or-later, BSD-3-Clause
  mkfs.ext4 (mke2fs), debugfs    GPL-2.0 (e2fsprogs ${'{E2FS}'}), libraries LGPL-2.0 / BSD / MIT
  OVMF firmware                  BSD-2-Clause-Patent and others (edk2, see SOURCES.txt)
  statically linked into QEMU    glib (LGPL-2.1-or-later), PCRE2 (BSD-3-Clause), zlib (zlib),
                                 musl (MIT), util-linux libraries and gettext's libintl (see SOURCES.txt)

The licence texts follow.
`;

export function notice(versions: Record<string, string>, texts: [string, string][]): string {
  const header = NOTICE_HEADER.replace('{QEMU}', versions.QEMU_VERSION).replace('{E2FS}', versions.E2FSPROGS_VERSION);
  return header + texts.map(([title, text]) => `\n${'='.repeat(78)}\n${title}\n${'='.repeat(78)}\n${text}`).join('');
}

export function sourcesText(version: string, versions: Record<string, string>, extra: string): string {
  const lines = [`Sources of the programs in this engine (nestlet ${version}). Every archive is in`, `nestlet-engine-${version}-sources.tar of the same release, and its SHA-256 is pinned in the build.`, ''];
  for (const key of ['QEMU', 'PASST', 'E2FSPROGS', 'PCRE2'])
    lines.push(`${key.toLowerCase()} ${versions[`${key}_VERSION`]}\n  ${versions[`${key}_URL`]}\n  sha256 ${versions[`${key}_SHA256`]}`);
  lines.push('', `Built in the image ${versions.ALPINE_IMAGE} with the recipe in scripts/engine/ of the repository at the tag of this release.`);
  lines.push('', 'Statically linked from the distribution packages of that image (sources: Alpine aports at the matching');
  lines.push('release, https://gitlab.alpinelinux.org/alpine/aports, and the upstream archives their APKBUILDs name):', '', extra.trim());
  return lines.join('\n') + '\n';
}
