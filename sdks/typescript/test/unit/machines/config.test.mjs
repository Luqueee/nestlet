import test from 'node:test';
import assert from 'node:assert/strict';
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { validate } from '../../../dist/host/config.js';
import { writeConfig } from '../../../dist/host/startup.js';

const baseHost = {
  executable: '/host',
  assets: {
    kernel: '/kernel',
    initramfs: '/initramfs',
    bootImage: '/boot',
    blankDisk: '/blank',
    cacheDir: '/cache',
  },
  backend: { kind: 'qemu', qemu: '/qemu', qemuImg: '/qemu-img' },
  images: { image: '/image' },
};

await test('writes the system section in host config form', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-system-'));
  try {
    const system = {
      store: '/store',
      firmware: { code: '/code.fd', varsTemplate: '/vars.fd' },
      bridges: ['br0'],
      maxMachines: 4,
    };
    const { config } = await writeConfig({ ...baseHost, system }, directory);
    assert.deepEqual(JSON.parse(await readFile(config, 'utf8')).system, {
      store: '/store',
      firmware: { code: '/code.fd', vars_template: '/vars.fd' },
      bridges: ['br0'],
      max_machines: 4,
    });
    const other = await writeConfig(baseHost, await mkdtemp(join(directory, 'b-')));
    assert.ok(!('system' in JSON.parse(await readFile(other.config, 'utf8'))));
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('writes the lease, capacity and limit options only when given', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-limits-'));
  try {
    const bare = await writeConfig(baseHost, await mkdtemp(join(directory, 'a-')));
    for (const key of ['lease_ms', 'max_records', 'max_active'])
      assert.ok(!(key in JSON.parse(await readFile(bare.config, 'utf8'))), key);
    const system = {
      store: '/store',
      firmware: { code: '/code.fd', varsTemplate: '/vars.fd' },
      bridges: ['br0'],
      defaultBridge: 'br0',
      nat: true,
      maxVolumeBytes: 10,
      volumeQuotaBytes: 20,
      maxArchiveBytes: 30,
    };
    const full = await writeConfig(
      { ...baseHost, leaseMs: 5000, maxRecords: 8, maxActive: 2, system },
      await mkdtemp(join(directory, 'b-')),
    );
    assert.partialDeepStrictEqual(
      /** @type {unknown} */ (JSON.parse(await readFile(full.config, 'utf8'))),
      {
        lease_ms: 5000,
        max_records: 8,
        max_active: 2,
        system: {
          store: '/store',
          firmware: { code: '/code.fd', vars_template: '/vars.fd' },
          bridges: ['br0'],
          default_bridge: 'br0',
          nat: true,
          max_volume_bytes: 10,
          volume_quota_bytes: 20,
          max_archive_bytes: 30,
        },
      },
    );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('rejects malformed lease, capacity and limit options', async () => {
  const linux = { platform: 'linux', arch: 'x64', kvm: '/dev/null' };
  const system = { store: '/store', firmware: { code: '/c', varsTemplate: '/v' } };
  const invalid = /Invalid Nestlet host configuration/;
  const bad = [
    { leaseMs: 0 },
    { maxRecords: 1.5 },
    { maxActive: -1 },
    { system: { ...system, defaultBridge: 'br0' } },
    { system: { ...system, bridges: ['br1'], defaultBridge: 'br0' } },
    { system: { ...system, nat: 'yes' } },
    { system: { ...system, maxVolumeBytes: 0 } },
    { system: { ...system, volumeQuotaBytes: 1.5 } },
    { system: { ...system, maxArchiveBytes: Number.MAX_SAFE_INTEGER + 1 } },
  ];
  for (const extra of bad)
    await assert.rejects(
      validate({ ...baseHost, ...extra }, linux),
      invalid,
      JSON.stringify(extra),
    );
});

await test('maps registry policies to snake_case and validates them', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-registries-'));
  try {
    const system = { store: '/store', firmware: { code: '/c', varsTemplate: '/v' } };
    const registries = [
      {
        name: 'registry.example',
        endpoint: 'https://r.example',
        insecureHttp: false,
        caFile: '/ca.pem',
        username: 'u',
        passwordFile: '/pw',
        tokenHosts: ['auth.example'],
      },
      { name: 'docker.io' },
    ];
    const { config } = await writeConfig(
      { ...baseHost, system: { ...system, registries } },
      directory,
    );
    assert.deepEqual(JSON.parse(await readFile(config, 'utf8')).system.registries, [
      {
        name: 'registry.example',
        endpoint: 'https://r.example',
        insecure_http: false,
        ca_file: '/ca.pem',
        username: 'u',
        password_file: '/pw',
        token_hosts: ['auth.example'],
      },
      { name: 'docker.io' },
    ]);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('rejects malformed registry policies', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-registries-'));
  try {
    const file = async (/** @type {string} */ name) => {
      const path = join(directory, name);
      await writeFile(path, '#!/bin/sh\n');
      await chmod(path, 0o755);
      return path;
    };
    const dirs = ['store', 'image', 'cache'].map((name) => join(directory, name));
    await Promise.all(dirs.map((path) => mkdir(path)));
    const system = {
      store: dirs[0],
      firmware: { code: await file('code.fd'), varsTemplate: await file('vars.fd') },
    };
    const host = {
      executable: await file('host'),
      assets: {
        kernel: await file('kernel'),
        initramfs: await file('initramfs'),
        bootImage: await file('boot'),
        blankDisk: await file('blank'),
        cacheDir: dirs[2],
      },
      backend: { kind: 'qemu' },
      images: { image: dirs[1] },
    };
    const linux = { platform: 'linux', arch: 'x64', kvm: '/dev/null' };
    await validate({ ...host, system: { ...system, registries: [{ name: 'a' }] } }, linux);
    const bad = [
      [{ name: '' }],
      [{ name: 'a' }, { name: 'a' }],
      [{ name: 'a', passwordFile: '/pw' }],
      [{ name: 'a', username: 'u' }],
      [{ name: 'a', username: 'u', passwordFile: 'relative' }],
      [{ name: 'a', caFile: 'relative' }],
      [{ name: 'a', insecureHttp: 'yes' }],
      [{ name: 'a', tokenHosts: [''] }],
      [{ name: 'a', password: 'inline' }],
      'a',
    ];
    for (const registries of bad)
      await assert.rejects(
        validate({ ...host, system: { ...system, registries } }, linux),
        /Invalid Nestlet host configuration/,
      );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

await test('rejects a system section with the vz backend or malformed fields', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'nestlet-system-'));
  try {
    const file = async (/** @type {string} */ name) => {
      const path = join(directory, name);
      await writeFile(path, '#!/bin/sh\n');
      await chmod(path, 0o755);
      return path;
    };
    const store = join(directory, 'store');
    const image = join(directory, 'image');
    const cacheDir = join(directory, 'cache');
    await Promise.all([mkdir(store), mkdir(image), mkdir(cacheDir)]);
    const system = {
      store,
      firmware: { code: await file('code.fd'), varsTemplate: await file('vars.fd') },
    };
    const host = {
      executable: await file('host'),
      assets: {
        kernel: await file('kernel'),
        initramfs: await file('initramfs'),
        bootImage: await file('boot'),
        blankDisk: await file('blank'),
        cacheDir,
      },
      backend: { kind: 'qemu' },
      images: { image },
    };
    const linux = { platform: 'linux', arch: 'x64', kvm: '/dev/null' };
    const mac = { platform: 'darwin', arch: 'arm64', kvm: '/nonexistent' };
    await validate({ ...host, system }, linux);
    await validate({ ...host, system: { ...system, bridges: ['br0'], maxMachines: 2 } }, linux);
    const invalid = /Invalid Nestlet host configuration/;
    await assert.rejects(
      validate({ ...host, backend: { kind: 'vz', helper: await file('helper') }, system }, mac),
      invalid,
    );
    await assert.rejects(
      validate({ ...host, system: { ...system, maxMachines: 0 } }, linux),
      invalid,
    );
    await assert.rejects(
      validate({ ...host, system: { ...system, bridges: [''] } }, linux),
      invalid,
    );
    await assert.rejects(
      validate({ ...host, system: { ...system, store: 'relative' } }, linux),
      /Invalid Nestlet host path/,
    );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});
