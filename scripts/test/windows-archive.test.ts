// The Windows archive: equal files give equal bytes, and its texts say where every source is.
import { expect, test } from 'bun:test';
import { mkdir, mkdtemp, readFile, rm, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { parseVersions, sourcesText as engineSources } from '../engine/pack-lib';
import { qboot } from '../guest/qboot';
import { Steps } from '../lib/run';
import { notice, packZip, sourcesText } from '../release/windows-lib';

const steps = new Steps((step, status) => `failed at: ${step} (exit ${status})`);

test('equal files give equal archives, whatever their modes, dates and order of creation', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-windows-archive-'));
  try {
    const names = ['README', 'bin/nestlet.exe', 'bin/qemu-img.exe', 'share/qemu/bios-256k.bin'];
    for (const [stage, order, mode, date] of [
      ['one', names, 0o755, new Date('2020-01-01')],
      ['two', names.toReversed(), 0o600, new Date('2024-06-01')],
    ] as const) {
      for (const name of order) {
        const file = join(dir, stage, name);
        await mkdir(dirname(file), { recursive: true });
        await writeFile(file, `content of ${name}`, { mode });
        await utimes(file, date, date);
      }
      await packZip(steps, join(dir, stage), join(dir, `${stage}.zip`));
    }
    expect((await readFile(join(dir, 'one.zip'))).equals(await readFile(join(dir, 'two.zip')))).toBe(true);

    const out = join(dir, 'out');
    expect(Bun.spawnSync(['python3', '-m', 'zipfile', '-e', join(dir, 'one.zip'), out]).exitCode).toBe(0);
    for (const name of names) expect(await readFile(join(out, name), 'utf8')).toBe(`content of ${name}`);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the notices name the pinned sources and where the release has them', async () => {
  const v = parseVersions(await Bun.file(`${import.meta.dir}/../engine/versions.env`).text());
  const linux = { version: '6.1', url: 'https://example.org/linux-6.1.tar.xz', sha256: 'c'.repeat(64) };
  const text = sourcesText('1.0.0', v, 'gcc-1.0\n', linux);
  // The names of the release files: engine/pack.ts makes the first, windows-archive.ts the second.
  for (const part of ['v1.0.0/nestlet-engine-1.0.0-sources.tar', 'v1.0.0/nestlet-1.0.0-x86_64-windows-sources.tar', 'linux-6.1.tar.xz', linux.sha256, 'gcc-1.0', v.ALPINE_IMAGE])
    expect(text).toContain(part);
  // Both archives ship qboot.rom, which is GPL: each names the source it carries.
  for (const sources of [text, engineSources('1.0.0', v, '')])
    for (const part of [qboot.name, qboot.url, qboot.sha256]) expect(sources).toContain(part);
  // Those that engine/windows.ts fetches.
  for (const key of ['QEMU', 'E2FSPROGS', 'PCRE2', 'GLIB', 'ZLIB', 'LIBFFI', 'PROXY_LIBINTL', 'MINGW_W64']) {
    expect(text).toContain(v[`${key}_URL`]);
    expect(text).toContain(v[`${key}_SHA256`]);
  }
  expect(text).not.toContain('undefined');
  expect(notice([['Linux COPYING', 'GPL text']])).toEndWith('GPL text');
});
