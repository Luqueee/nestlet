// The engine's texts and the SDK pins `release:prepare sdk` writes.
import { expect, test } from 'bun:test';
import { chmod, mkdir, mkdtemp, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { engineManifest, notice, parseVersions, sourcesText } from '../engine/pack-lib';
import { engineDigest, pinNpmEngine } from '../release/version';

const digest = 'a'.repeat(64);

test('engine manifest is ordered, covers assets, and detects corruption and symlinks', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-engine-manifest-'));
  try {
    await mkdir(join(dir, 'guest'));
    await mkdir(join(dir, 'bin'));
    await Bun.write(join(dir, 'guest', 'SHA256SUMS'), 'guest checksums');
    await Bun.write(join(dir, 'bin', 'qemu'), 'original');
    const manifest = await engineManifest(dir, '0.6.0');
    await Bun.write(join(dir, 'MANIFEST.json'), manifest);
    const parsed = JSON.parse(manifest);
    expect(parsed.version).toBe('0.6.0');
    expect(parsed.platform).toBe('linux-x86_64');
    expect(Object.keys(parsed.files)).toEqual(['bin/qemu', 'guest/SHA256SUMS']);
    expect(await engineManifest(dir, '0.6.0')).toBe(manifest);
    await Bun.write(join(dir, 'bin', 'qemu'), 'corrupted');
    expect(JSON.parse(await engineManifest(dir, '0.6.0')).files['bin/qemu']).not.toBe(parsed.files['bin/qemu']);
    await symlink('qemu', join(dir, 'bin', 'link'));
    await expect(engineManifest(dir, '0.6.0')).rejects.toThrow('symlink');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('the published npm engine includes its ROMs and integrity manifest', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-engine-npm-'));
  try {
    await Bun.write(join(dir, 'package.json'), await Bun.file(`${import.meta.dir}/../../sdks/typescript-engine/package.json`).text());
    await mkdir(join(dir, 'share', 'qemu'), { recursive: true });
    await Bun.write(join(dir, 'share', 'qemu', 'bios-256k.bin'), 'rom');
    await Bun.write(join(dir, 'MANIFEST.json'), '{}');
    const child = Bun.spawn(['npm', 'pack', '--dry-run', '--json'], {
      cwd: dir,
      env: { ...Bun.env, npm_config_cache: join(dir, '.npm-cache') },
      stdout: 'pipe',
      stderr: 'pipe',
    });
    const output = await new Response(child.stdout).text();
    const error = await new Response(child.stderr).text();
    expect(await child.exited, error).toBe(0);
    const files = JSON.parse(output)[0].files.map((file: { path: string }) => file.path);
    expect(files).toContain('share/qemu/bios-256k.bin');
    expect(files).toContain('MANIFEST.json');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('versions.env is read as KEY=VALUE and pins every program of the engine', async () => {
  const text = await Bun.file(`${import.meta.dir}/../engine/versions.env`).text();
  const versions = parseVersions(text);
  for (const key of ['QEMU', 'PASST', 'E2FSPROGS', 'PCRE2', 'VIRTIOFSD', 'LIBSECCOMP', 'LIBCAPNG']) {
    expect(versions[`${key}_VERSION`]).toBeTruthy();
    expect(versions[`${key}_URL`]).toStartWith('https://');
    expect(versions[`${key}_SHA256`]).toMatch(/^[0-9a-f]{64}$/);
  }
  expect(versions.ALPINE_IMAGE).toMatch(/@sha256:[0-9a-f]{64}$/);
  expect(parseVersions('# c\nA=1\nbad line\nB=two')).toEqual({ A: '1', B: 'two' });
});

test('NOTICE carries every licence text and SOURCES.txt every pinned archive', () => {
  const versions = { QEMU_VERSION: '1', E2FSPROGS_VERSION: '2', PASST_VERSION: 'p', PCRE2_VERSION: 'r', VIRTIOFSD_VERSION: 'v', VIRTIOFSD_URL: 'u5', VIRTIOFSD_SHA256: 'h5', LIBSECCOMP_VERSION: 'l', LIBSECCOMP_URL: 'u6', LIBSECCOMP_SHA256: 'h6', LIBCAPNG_VERSION: 'c', LIBCAPNG_URL: 'u7', LIBCAPNG_SHA256: 'h7', QEMU_URL: 'u1', PASST_URL: 'u2', E2FSPROGS_URL: 'u3', PCRE2_URL: 'u4', QEMU_SHA256: 'h1', PASST_SHA256: 'h2', E2FSPROGS_SHA256: 'h3', PCRE2_SHA256: 'h4', ALPINE_IMAGE: 'alpine@sha256:x' };
  expect(notice(versions, [['qemu-COPYING', 'GPL TEXT'], ['pcre2', 'BSD TEXT']])).toMatch(/qemu-COPYING[\s\S]*GPL TEXT[\s\S]*pcre2[\s\S]*BSD TEXT/);
  const sources = sourcesText('9.9.9', versions, 'glib-2.0');
  for (const needle of ['u1', 'u2', 'u3', 'u4', 'u5', 'u6', 'u7', 'h6', 'h7', 'h1', 'h4', 'h5', 'alpine@sha256:x', 'glib-2.0', '9.9.9']) expect(sources).toContain(needle);
});

test('the npm engine pin is rewritten in place', () => {
  const npm = pinNpmEngine('{"name":"nestlet","version":"0.7.0","optionalDependencies":{"x":"1.0.0"}}', '0.6.0', digest, digest);
  expect(JSON.parse(npm).optionalDependencies).toEqual({ x: '1.0.0', '@nestlet/engine-linux-x64': '0.6.0' });
  expect(JSON.parse(npm).nestletEmbedded).toEqual({ version: '0.6.0', manifestSha256: digest, addonSha256: digest });
  expect(npm.endsWith('\n')).toBe(true);
});

test('a bad cached source is refused without deleting it', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-engine-source-'));
  try {
    const versions = parseVersions(await Bun.file(`${import.meta.dir}/../engine/versions.env`).text());
    const source = join(dir, versions.QEMU_URL.split('/').at(-1)!);
    await Bun.write(source, 'invalid archive');
    for (const tool of ['docker', 'curl']) {
      const file = join(dir, tool);
      await Bun.write(file, '');
      await chmod(file, 0o755);
    }
    const child = Bun.spawn([process.execPath, `${import.meta.dir}/../engine/build.ts`, join(dir, 'out'), dir], {
      env: { ...Bun.env, PATH: dir },
      stdout: 'pipe',
      stderr: 'pipe',
    });
    const error = await new Response(child.stderr).text();
    expect(await child.exited).not.toBe(0);
    expect(error).toContain('does not match its pinned SHA-256');
    expect(await Bun.file(source).text()).toBe('invalid archive');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test('an engine checksum file must name the engine file it checksums', () => {
  expect(engineDigest(`${digest}  nestlet-engine-0.5.0-x86_64-linux.tar.gz\n`, 'nestlet-engine-0.5.0-x86_64-linux.tar.gz')).toBe(digest);
  expect(() => engineDigest(`${digest}  other.tar.gz\n`, 'nestlet-engine-0.5.0-x86_64-linux.tar.gz')).toThrow('does not name');
  expect(() => engineDigest('nothex  nestlet-engine-0.5.0-x86_64-linux.tar.gz', 'nestlet-engine-0.5.0-x86_64-linux.tar.gz')).toThrow();
});
