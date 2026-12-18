import type { ChildProcess } from 'node:child_process';
import { stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { HostRpcError, type HostConnection } from '../rpc/connection';
import type { NestletClientOptions } from '../model/core';

const ready = new Set([5, 12]);
const retryable = new Set([4, 14]);

export async function waitForHost(
  connection: HostConnection,
  child: ChildProcess,
  signal: AbortSignal,
  failed: () => boolean,
): Promise<void> {
  const startup = AbortSignal.any([signal, AbortSignal.timeout(10_000)]);
  while (true) {
    startup.throwIfAborted();
    if (failed() || child.exitCode !== null || child.signalCode !== null)
      throw new Error('Nestlet host exited during startup');
    try {
      await connection.probe(startup);
      throw new Error('Nestlet readiness returned an unexpected machine');
    } catch (error) {
      if (!(error instanceof HostRpcError)) throw error;
      // NOT_FOUND from a host with machines, UNIMPLEMENTED from one without `system`.
      if (ready.has(error.code)) return;
      if (!retryable.has(error.code)) throw error;
    }
    await delay(50, undefined, { signal: startup });
  }
}

export async function checkPermissions(
  directory: string,
  config: string,
  socket: string,
): Promise<void> {
  const [dir, cfg, sock] = await Promise.all([stat(directory), stat(config), stat(socket)]);
  if (
    !sock.isSocket() ||
    (sock.mode & 0o7777) !== 0o600 ||
    (dir.mode & 0o7777) !== 0o700 ||
    (cfg.mode & 0o7777) !== 0o600 ||
    [dir, cfg, sock].some((entry) => entry.uid !== process.getuid?.())
  )
    throw new Error('Nestlet launcher permissions are invalid');
}

export async function writeConfig(
  host: Extract<NestletClientOptions, { host: unknown }>['host'],
  directory: string,
): Promise<{ config: string; socket: string }> {
  const config = join(directory, 'host.json');
  const socket = join(directory, 'host.sock');
  const { kernel, initramfs, bootImage, blankDisk, cacheDir, mkfsExt4 } = host.assets;
  const { backend } = host;
  const data = JSON.stringify({
    socket,
    assets: {
      kernel,
      initramfs,
      boot_image: bootImage,
      blank_disk: blankDisk,
      cache_dir: cacheDir,
      mkfs_ext4: mkfsExt4,
    },
    backend:
      backend.kind === 'vz'
        ? { kind: backend.kind, helper: backend.helper }
        : { kind: backend.kind, qemu: backend.qemu, qemu_img: backend.qemuImg },
    images: host.images,
    system: host.system && systemSection(host.system),
    lease_ms: host.leaseMs,
  });
  if (Buffer.byteLength(data) > 65536) throw new Error('Nestlet host configuration is too large');
  await writeFile(config, data, { mode: 0o600, flag: 'wx' });
  return { config, socket };
}

type System = NonNullable<Extract<NestletClientOptions, { host: unknown }>['host']['system']>;

function buildSection(build: System['build']): object | undefined {
  return (
    build && {
      disk_id: build.diskId,
      networks: build.networks,
      cache_bytes: build.cacheBytes,
      max_context_bytes: build.maxContextBytes,
      output_bytes: build.outputBytes,
      cpus: build.cpus,
      memory_mib: build.memoryMib,
    }
  );
}

function systemSection(system: System): object {
  return {
    store: system.store,
    firmware: {
      code: system.firmware.code,
      vars_template: system.firmware.varsTemplate,
    },
    bridges: system.bridges,
    default_bridge: system.defaultBridge,
    nat: system.nat,
    max_machines: system.maxMachines,
    max_volume_bytes: system.maxVolumeBytes,
    volume_quota_bytes: system.volumeQuotaBytes,
    max_archive_bytes: system.maxArchiveBytes,
    build: buildSection(system.build),
    registries: system.registries?.map((registry) => ({
      name: registry.name,
      endpoint: registry.endpoint,
      insecure_http: registry.insecureHttp,
      ca_file: registry.caFile,
      username: registry.username,
      password_file: registry.passwordFile,
      token_hosts: registry.tokenHosts,
    })),
  };
}
