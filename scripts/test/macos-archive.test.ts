// The macOS archive holds a 16 GiB disk: it must cost its data only, and not depend on where the file has holes.
import { expect, test } from 'bun:test';
import { mkdir, mkdtemp, open, readFile, rm, stat, truncate, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Steps } from '../lib/run';
import { parseVersions } from '../engine/pack-lib';
import { notice, packStage, sourcesText } from '../release/macos-lib';

const steps = new Steps((step, status) => `failed at: ${step} (exit ${status})`);
const MiB = 1024 * 1024;

test('equal files give equal archives, and a disk unpacks with its holes', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-macos-archive-'));
  try {
    const disk = 'share/nestlet/guest/1.0.0/blank.raw';
    for (const [stage, written] of [['holes', false], ['zeros', true]] as const) {
      const guest = join(dir, stage, 'share/nestlet/guest/1.0.0');
      await mkdir(guest, { recursive: true });
      await mkdir(join(dir, stage, 'bin'));
      await writeFile(join(dir, stage, 'README'), 'readme');
      // An artifact of a CI job comes without its execution bit.
      await writeFile(join(dir, stage, 'bin/nestlet'), 'program', { mode: written ? 0o600 : 0o755 });
      await writeFile(join(guest, 'kernel'), Buffer.alloc(MiB));
      await writeFile(join(guest, 'boot.raw'), '');
      await truncate(join(guest, 'boot.raw'), MiB);
      const file = await open(join(dir, stage, disk), 'w');
      // A real disk always has some hole; what changes is how many of its zeros were written.
      if (written) await file.write(Buffer.alloc(8 * MiB), 0, 8 * MiB, 0);
      await file.write('start', 4096);
      await file.write('end', 20 * MiB);
      await file.truncate(64 * MiB);
      await file.close();
      await packStage(steps, join(dir, stage), join(dir, `${stage}.tar`));
    }
    const tar = await readFile(join(dir, 'holes.tar'));
    expect(tar.equals(await readFile(join(dir, 'zeros.tar')))).toBe(true);
    expect(tar.length).toBeLessThan(2 * MiB);

    const listed = Bun.spawnSync(['tar', '--numeric-owner', '-tvf', join(dir, 'holes.tar')]).stdout.toString();
    expect(listed).toMatch(/^-rwxr-xr-x 0\/0 .* bin\/nestlet$/m);
    expect(listed.trim().split('\n').map((line) => line.split(' ').at(-1))).toEqual([
      'README', 'bin/', 'bin/nestlet', 'share/', 'share/nestlet/', 'share/nestlet/guest/', 'share/nestlet/guest/1.0.0/',
      'share/nestlet/guest/1.0.0/kernel', 'share/nestlet/guest/1.0.0/blank.raw', 'share/nestlet/guest/1.0.0/boot.raw',
    ]);

    const out = join(dir, 'out');
    await mkdir(out);
    expect(Bun.spawnSync(['tar', '-xf', join(dir, 'zeros.tar'), '-C', out]).exitCode).toBe(0);
    const unpacked = await stat(join(out, disk));
    expect(unpacked.size).toBe(64 * MiB);
    expect(unpacked.blocks * 512).toBeLessThan(MiB);
    expect((await readFile(join(out, disk))).equals(await readFile(join(dir, 'holes', disk)))).toBe(true);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the notices name the pinned sources and where the release has them', async () => {
  const v = parseVersions(await Bun.file(`${import.meta.dir}/../engine/versions.env`).text());
  const linux = { version: '6.1', url: 'https://example.org/linux-6.1.tar.xz', sha256: 'c'.repeat(64) };
  const text = sourcesText('1.0.0', { version: v.E2FSPROGS_VERSION, url: v.E2FSPROGS_URL, sha256: v.E2FSPROGS_SHA256 }, linux);
  // The names of the release files: engine/pack.ts makes the first, macos-archive.ts the second.
  for (const part of ['v1.0.0/nestlet-engine-1.0.0-sources.tar', 'v1.0.0/nestlet-1.0.0-aarch64-macos-sources.tar', 'linux-6.1.tar.xz', v.E2FSPROGS_SHA256, linux.sha256])
    expect(text).toContain(part);
  expect(text).not.toContain('undefined');
  expect(notice([['Linux COPYING', 'GPL text']])).toEndWith('GPL text');
});
