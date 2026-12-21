import { expect, test } from 'bun:test';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { root } from '../lib/root';

test('installer refuses a bad checksum without touching installed binaries or invoking sudo', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-installer-'));
  try {
    const downloads = join(dir, 'downloads');
    const installed = join(dir, 'installed');
    const bin = join(dir, 'bin');
    await Promise.all([downloads, installed, bin].map((path) => mkdir(path)));
    const archive = 'nestlet-1.2.3-x86_64-linux-musl.tar.gz';
    await writeFile(join(downloads, archive), 'not the signed archive');
    await writeFile(join(downloads, `${archive}.sha256`), `${'0'.repeat(64)}  ${archive}\n`);
    for (const name of ['nestlet', 'nestletd']) await writeFile(join(installed, name), `old ${name}`);
    await writeFile(join(bin, 'sudo'), `#!/bin/sh\necho called > '${dir}/sudo-called'\nexit 1\n`, { mode: 0o755 });
    const run = Bun.spawnSync(['/bin/sh', `${root}/install/install.sh`], {
      env: { ...process.env, PATH: `${bin}:/usr/bin:/bin`, NESTLET_VERSION: '1.2.3', NESTLET_DOWNLOAD_BASE: `file://${downloads}`, NESTLET_INSTALL_DIR: installed },
    });
    expect(run.exitCode).not.toBe(0);
    expect(run.stderr.toString()).toContain('does not match its SHA-256');
    for (const name of ['nestlet', 'nestletd']) expect(await readFile(join(installed, name), 'utf8')).toBe(`old ${name}`);
    expect(await Bun.file(join(dir, 'sudo-called')).exists()).toBe(false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('installer installs both verified release binaries into the user destination', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-installer-'));
  try {
    const stage = join(dir, 'stage');
    const downloads = join(dir, 'downloads');
    const installed = join(dir, 'installed');
    const bin = join(dir, 'bin');
    await mkdir(join(stage, 'bin'), { recursive: true });
    await mkdir(downloads);
    await mkdir(bin);
    await writeFile(join(bin, 'sudo'), `#!/bin/sh\necho called > '${dir}/sudo-called'\nexit 1\n`, { mode: 0o755 });
    for (const name of ['nestlet', 'nestletd']) await writeFile(join(stage, 'bin', name), `new ${name}`);
    const archive = 'nestlet-1.2.3-x86_64-linux-musl.tar.gz';
    const packed = Bun.spawnSync(['tar', '-czf', join(downloads, archive), '-C', stage, 'bin/nestlet', 'bin/nestletd']);
    expect(packed.exitCode).toBe(0);
    const digest = createHash('sha256').update(await readFile(join(downloads, archive))).digest('hex');
    await writeFile(join(downloads, `${archive}.sha256`), `${digest}  ${archive}\n`);
    const run = Bun.spawnSync(['/bin/sh', `${root}/install/install.sh`], {
      env: { ...process.env, PATH: `${bin}:/usr/bin:/bin`, NESTLET_VERSION: '1.2.3', NESTLET_DOWNLOAD_BASE: `file://${downloads}`, NESTLET_INSTALL_DIR: installed },
    });
    expect(run.exitCode).toBe(0);
    expect(run.stdout.toString()).toContain('nestlet daemon install');
    for (const name of ['nestlet', 'nestletd']) expect(await readFile(join(installed, name), 'utf8')).toBe(`new ${name}`);
    expect(await Bun.file(join(dir, 'sudo-called')).exists()).toBe(false);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
