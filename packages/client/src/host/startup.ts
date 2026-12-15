import type { ChildProcess } from 'node:child_process';
import { stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { HostRpcError, type HostConnection } from '../rpc/connection.js';
import type { NestletClientOptions } from '../model.js';
import { probeId } from '../rpc/channel.js';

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
      await connection.inspect(probeId, startup);
      throw new Error('Nestlet readiness returned an unexpected workspace');
    } catch (error) {
      if (!(error instanceof HostRpcError)) throw error;
      if (error.code === 5) return;
      if (error.code !== 4 && error.code !== 14) throw error;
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
    system: host.system && {
      store: host.system.store,
      firmware: {
        code: host.system.firmware.code,
        vars_template: host.system.firmware.varsTemplate,
      },
      bridges: host.system.bridges,
      max_machines: host.system.maxMachines,
      build: buildSection(host.system.build),
      registries: host.system.registries?.map((registry) => ({
        name: registry.name,
        endpoint: registry.endpoint,
        insecure_http: registry.insecureHttp,
        ca_file: registry.caFile,
        username: registry.username,
        password_file: registry.passwordFile,
        token_hosts: registry.tokenHosts,
      })),
    },
    lease_ms: 3000,
    max_records: 128,
    max_active: 16,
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
