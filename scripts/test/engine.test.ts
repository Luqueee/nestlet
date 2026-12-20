// The engine's texts and the SDK pins `release:prepare sdk` writes.
import { expect, test } from 'bun:test';
import { chmod, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { notice, parseVersions, sourcesText } from '../engine/pack-lib';
import { engineDigest, pinGoEngine, pinNpmEngine } from '../release/version';

const digest = 'a'.repeat(64);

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

test('the Go pin and the npm pin are rewritten in place, and a damaged file is refused', () => {
  const go = 'package nestlet\n\nconst engineVersion = "0.5.0"\nconst engineSHA256 = ""\n';
  expect(pinGoEngine(go, '0.6.0', digest)).toBe(`package nestlet\n\nconst engineVersion = "0.6.0"\nconst engineSHA256 = "${digest}"\n`);
  expect(() => pinGoEngine('package nestlet\n', '0.6.0', digest)).toThrow('engine_pin.go');
  expect(() => pinGoEngine(go, '0.6.0', 'abc')).toThrow('not a SHA-256');
  const npm = pinNpmEngine('{"name":"nestlet","version":"0.7.0","optionalDependencies":{"x":"1.0.0"}}', '0.6.0');
  expect(JSON.parse(npm).optionalDependencies).toEqual({ x: '1.0.0', '@nestlet/engine-linux-x64': '0.6.0' });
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
