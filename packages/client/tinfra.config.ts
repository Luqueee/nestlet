// The project of the real-host tests: what they need from the machine (a real `nestlet-host`
// with QEMU/KVM) is declared here, and `npm run test:real` runs them through Tinfra.
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
// The default export is the same object as the named `tinfra`; the rule objects to the shared name.
// oxlint-disable-next-line import/no-named-as-default
import tinfra, { service } from 'tinfra';
import { startFakeHost } from './test/support/fake-host.mjs';
import { hostConfig, realClient } from './test/support/real-support.mjs';
import type { FakeHost } from './test/support/fake-host.mjs';
import type { SystemOptions } from './dist/index.js';
import type { Lab, RealClient } from './test/support/real-support.mjs';

const registries = [
  { name: 'docker.io', endpoint: 'registry-1.docker.io', token_hosts: ['auth.docker.io'] },
];

/** QEMU processes on this host; the suite assumes it owns them. */
function countQemus(): number {
  try {
    return Number(execFileSync('pgrep', ['-c', 'qemu-system'], { encoding: 'utf8' }));
  } catch {
    return 0; // pgrep exits 1 when nothing matches
  }
}

function noStrayQemu(): void {
  if (countQemus() !== 0) throw new Error('a QEMU process outlived its host');
}

/** The value of an input only some tests need, or one error naming its variable. */
function optional(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} must be set`);
  return value;
}

/** The paths of the real host, read once. A missing variable is one error naming all of them. */
function readLab(): Lab {
  const unset: string[] = [];
  const absent: string[] = [];
  const read = (name: string, isPath = true) => {
    const value = process.env[name] ?? '';
    if (!value) unset.push(name);
    else if (isPath && !existsSync(value)) absent.push(name);
    return value;
  };
  const lab: Lab = {
    hostBin: read('NESTLET_HOST_BIN'),
    kernel: read('NESTLET_KERNEL'),
    initramfs: read('NESTLET_INITRAMFS'),
    bootImage: read('NESTLET_BOOT_IMAGE'),
    blankDisk: read('NESTLET_BLANK_DISK'),
    cacheDir: read('NESTLET_CACHE_DIR'),
    imageDir: read('NESTLET_IMAGE_DIR'),
    systemDiskStore: read('NESTLET_SYSTEM_DISK_STORE'),
    systemDiskId: read('NESTLET_SYSTEM_DISK_ID', false),
    ovmfCode: read('NESTLET_OVMF_CODE'),
    ovmfVars: read('NESTLET_OVMF_VARS'),
  };
  if (unset.length || absent.length)
    throw new Error(
      `The real-host tests need their environment (README, "Real-host tests"). ` +
        (unset.length ? `Unset: ${unset.join(', ')}. ` : '') +
        (absent.length ? `Naming a path that does not exist: ${absent.join(', ')}.` : ''),
    );
  return lab;
}

/** A real `nestlet-host` as a Tinfra resource: its config is written into a private directory and it is ready once its socket accepts connections. */
function hostService(maxMachines: number, system: Record<string, unknown> = {}) {
  const lab = readLab();
  return service({
    command: [lab.hostBin, '{dir}/host.json'],
    files: { 'host.json': JSON.stringify(hostConfig(lab, '{dir}/host.sock', maxMachines, system)) },
    ready: { type: 'socket', path: '{dir}/host.sock', timeoutMs: 20_000 },
  });
}

const t = tinfra
  .value('lab', readLab, { scope: 'session' })
  // The OCI fixture archive the image tests boot.
  .value('ociArchive', () => optional('NESTLET_OCI_ARCHIVE'), { scope: 'session' })
  // QEMU processes now (`count()`); a test that leaves one behind fails when it ends.
  .value('qemus', () => ({ count: countQemus }), {
    scope: 'test',
    dispose: noStrayQemu,
  })
  // `realClient(maxMachines, extra?)`: a client that starts and owns its own host, closed when
  // the test ends. Machines left running after that fail the test.
  .value(
    'realClient',
    ({ lab }) => {
      const clients: RealClient[] = [];
      const open = (maxMachines: number, extra?: Partial<SystemOptions>) => {
        const client = realClient(lab, maxMachines, extra);
        clients.push(client);
        return client;
      };
      return Object.assign(open, { closeAll: () => Promise.all(clients.map((c) => c.close())) });
    },
    {
      scope: 'test',
      needs: ['lab', 'qemus'],
      dispose: async (open) => {
        await open.closeAll();
      },
    },
  )
  // A real host with the limits the real tests share (4 machines, Docker Hub). Each test file
  // starts its own and stops it when the file ends; its `socket` is what the
  // `@nestlet/client/machines` entry point connects to through NESTLET_SOCKET.
  .bind('host', () => hostService(4, { registries }), { fresh: 'suite' })
  // The same, with the isolated build VM.
  .bind(
    'buildHost',
    () =>
      hostService(4, {
        registries,
        build: { disk_id: optional('NESTLET_BUILD_DISK_ID'), memory_mib: 2048 },
      }),
    { fresh: 'suite' },
  )
  // `fakeHost(tool)`: a host with placeholder assets and a QEMU stand-in running the shell body
  // `tool`; no guest boots. Stopped when the test ends.
  .value(
    'fakeHost',
    ({ lab }) => {
      const started: FakeHost[] = [];
      const start = async (tool: string) => {
        const host = await startFakeHost(lab.hostBin, tool);
        started.push(host);
        return host;
      };
      return Object.assign(start, {
        stopAll: async () => {
          for (const host of started.splice(0)) await host.stop();
        },
      });
    },
    {
      scope: 'test',
      needs: ['lab'],
      dispose: (start) => start.stopAll(),
    },
  );

export default t;
