// Real KVM test; run explicitly with NESTLET_OCI_ARCHIVE and the packaged native engine installed.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { constants, createReadStream, existsSync } from 'node:fs';
import { access, mkdtemp, readFile, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { createNestletClient, MachineError } from '../../dist/index.js';
import type { NestletClient } from '../../dist/index.js';
import { startEmbedded } from './embedded-host.ts';

async function descendants(root: number): Promise<Set<number>> {
  const parents = new Map<number, number>();
  for (const name of await readdir('/proc')) {
    if (!/^\d+$/.test(name)) continue;
    try {
      const stat = await readFile(`/proc/${name}/stat`, 'utf8');
      const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
      parents.set(Number(name), Number(fields[1]));
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    }
  }
  const found = new Set<number>();
  let changed = true;
  while (changed) {
    changed = false;
    for (const [pid, parent] of parents) {
      if (!found.has(pid) && (parent === root || found.has(parent))) {
        found.add(pid);
        changed = true;
      }
    }
  }
  return found;
}

async function stopped(pid: number, start: string): Promise<boolean> {
  try {
    const stat = await readFile(`/proc/${pid}/stat`, 'utf8');
    const fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    return fields[19] !== start || fields[0] === 'Z' || fields[0] === 'X';
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    return true;
  }
}

async function waitForChildren(identities: Map<number, string>): Promise<void> {
  const deadline = Date.now() + 10_000;
  while (identities.size) {
    for (const [pid, start] of identities) if (await stopped(pid, start)) identities.delete(pid);
    if (identities.size === 0) return;
    assert.ok(
      Date.now() < deadline,
      `children survived SIGKILL: ${[...identities.keys()].join(', ')}`,
    );
    await delay(25);
  }
}

async function cleanup(clients: NestletClient[], stop: () => Promise<void>): Promise<unknown[]> {
  const failures: unknown[] = [];
  for (const result of await Promise.allSettled(clients.map((client) => client.close())))
    if (result.status === 'rejected') failures.push(result.reason);
  try {
    await stop();
  } catch (error) {
    failures.push(error);
  }
  return failures;
}

await test(
  'embedded KVM, absent and old daemons, volatile state and confirmed cleanup',
  { timeout: 600_000 },
  async () => {
    assert.equal(process.platform, 'linux', 'embedded conformance requires Linux');
    assert.equal(process.arch, 'x64', 'embedded conformance requires x86-64');
    await access('/dev/kvm', constants.R_OK | constants.W_OK);
    const archive = process.env.NESTLET_OCI_ARCHIVE;
    assert.ok(archive, 'set NESTLET_OCI_ARCHIVE to the conformance OCI archive');
    await access(archive, constants.R_OK);
    for (const oldDaemon of [false, true]) {
      const before = await descendants(process.pid);
      const host = await startEmbedded({ oldDaemon });
      const clients: NestletClient[] = [];
      let primary: unknown;
      let failed = false;
      try {
        const first = createNestletClient();
        clients.push(first);
        await first.machines.negotiate();
        const image = await first.machines.loadImage(archive, { tag: 'embedded-test:1' });
        const volume = await first.machines.createVolume('embedded-test-volume');
        const machine = await first.machines
          .builder('embedded-test-machine')
          .image(image)
          .cpus(1)
          .memoryMiB(512)
          .mount(volume.name, '/data')
          .start();
        const command = await machine.exec(['/workload', 'check-no-entrypoint']);
        assert.equal(
          command.exitCode,
          0,
          `guest command: ${Buffer.from(command.stderr).toString()}`,
        );
        await machine.files.write('/data/value', 'embedded share');
        assert.equal(
          Buffer.from(await machine.files.read('/data/value')).toString(),
          'embedded share',
        );
        const live = [...(await descendants(process.pid))].filter((pid) => !before.has(pid));
        assert.ok(live.length > 0, 'a real VM must have live child processes');
        await Promise.all([first.close(), first.close()]);
        for (const pid of live)
          assert.equal(existsSync(`/proc/${pid}`), false, `child ${pid} survived close`);
        await assert.rejects(first.machines.listImages());
        const second = createNestletClient();
        clients.push(second);
        assert.deepEqual(
          (await second.machines.listImages()).map(({ digest }) => digest),
          [image.digest],
          'a new runtime must find the images of the previous one',
        );
        assert.deepEqual(
          await second.machines.listMachines(),
          [],
          'a new runtime must not inherit machines',
        );
        await second.close();
      } catch (error) {
        primary = error;
        failed = true;
      }
      const failures = await cleanup(clients, () => host.stop());
      if (failures.length) {
        const errors = failed ? [primary, ...failures] : failures;
        throw new AggregateError(
          errors,
          errors
            .map((error) => (error instanceof Error ? error.message : String(error)))
            .join('; '),
          { cause: primary },
        );
      }
      if (failed) throw primary;
    }
  },
);

await test(
  'system disk import is volatile and leaves the original intact',
  { timeout: 600_000, skip: !process.env.NESTLET_TEST_SYSTEM_DISK },
  async () => {
    const path = process.env.NESTLET_TEST_SYSTEM_DISK;
    assert.ok(path);
    const host = await startEmbedded({ oldDaemon: true });
    const clients: NestletClient[] = [];
    let primary: unknown;
    let failed = false;
    try {
      const client = createNestletClient();
      clients.push(client);
      const source = { path, id: 'embedded-system', role: 'system' };
      const cancelledClient = createNestletClient();
      clients.push(cancelledClient);
      const cancelled = assert.rejects(cancelledClient.machines.importSystemDisk(source));
      await cancelledClient.close();
      await cancelled;
      const disk = await client.machines.importSystemDisk(source);
      const hash = createHash('sha256');
      for await (const chunk of createReadStream(path)) hash.update(chunk as Buffer);
      assert.equal(disk.digest, hash.digest('hex'));
      assert.equal((await client.machines.openDisk(source.id)).id, source.id);
      await assert.rejects(
        client.machines.importSystemDisk(source),
        (error) => error instanceof MachineError && error.kind === 'already-exists',
      );
      await assert.rejects(
        client.machines.importSystemDisk({ path: '/dev/null', id: 'bad', role: 'system' }),
        (error) => error instanceof MachineError && error.kind === 'invalid-argument',
      );
      await assert.rejects(
        client.machines.openDisk('bad'),
        (error) => error instanceof MachineError && error.kind === 'not-found',
      );
      await client.close();
      const next = createNestletClient();
      clients.push(next);
      await assert.rejects(
        next.machines.openDisk(source.id),
        (error) => error instanceof MachineError && error.kind === 'not-found',
      );
    } catch (error) {
      primary = error;
      failed = true;
    }
    const failures = await cleanup(clients, () => host.stop());
    if (failures.length) {
      const errors = failed ? [primary, ...failures] : failures;
      throw new AggregateError(errors, 'system disk import cleanup failed', { cause: primary });
    }
    if (failed) throw primary;
  },
);

await test(
  'SIGKILL of an SDK process stops its VM and leaves its files to the next runtime',
  { timeout: 600_000 },
  async () => {
    assert.ok(process.env.NESTLET_OCI_ARCHIVE, 'set NESTLET_OCI_ARCHIVE to the OCI archive');
    const dataDir = await mkdtemp(join(tmpdir(), 'nestlet-sigkill-'));
    const program = `
    import { createNestletClient } from ${JSON.stringify(new URL('../../dist/index.js', import.meta.url).href)};
    const client = createNestletClient({ dataDir: ${JSON.stringify(dataDir)} });
    const image = await client.machines.loadImage(process.env.NESTLET_OCI_ARCHIVE, { tag: 'sigkill:1' });
    const volume = await client.machines.createVolume('sigkill');
    await client.machines.builder('sigkill').image(image).cpus(1).memoryMiB(512).mount(volume.name, '/data').start();
    process.on('message', () => {});
    process.send('ready');
  `;
    const child = spawn(process.execPath, ['--input-type=module', '--eval', program], {
      stdio: ['ignore', 'ignore', 'pipe', 'ipc'],
    });
    let stderr = '';
    assert.ok(child.stderr);
    child.stderr.setEncoding('utf8').on('data', (data: string) => {
      stderr += data;
    });
    try {
      const ready = await Promise.race([
        once(child, 'message').then(([message]) => message),
        once(child, 'exit').then(() => {
          throw new Error(`SDK process exited before starting the VM: ${stderr}`);
        }),
      ]);
      assert.equal(ready, 'ready');
      assert.ok(child.pid);
      const live = await descendants(child.pid);
      const identities = new Map<number, string>();
      const commands: string[] = [];
      for (const pid of live) {
        const stat = await readFile(`/proc/${pid}/stat`, 'utf8');
        const start = stat.slice(stat.lastIndexOf(')') + 2).split(' ')[19];
        assert.ok(start, `missing start time for process ${pid}`);
        identities.set(pid, start);
        commands.push(await readFile(`/proc/${pid}/cmdline`, 'utf8'));
      }
      assert.ok(
        commands.some((command) => command.includes('qemu-system-x86_64')),
        'QEMU is running',
      );
      assert.ok(
        commands.some((command) => command.includes('virtiofsd')),
        'virtiofsd is running',
      );
      child.kill('SIGKILL');
      await once(child, 'exit');
      await waitForChildren(identities);
      const run = join(dataDir, 'run');
      assert.notDeepEqual(
        await readdir(run),
        [],
        'nobody has removed the files of the machine yet',
      );
      const next = createNestletClient({ dataDir });
      const images = await next.machines.listImages();
      assert.deepEqual(
        images.map(({ tags }) => tags),
        [['sigkill:1']],
      );
      await next.close();
      assert.deepEqual(await readdir(run), [], 'the next runtime removes them');
    } finally {
      if (child.exitCode === null && child.signalCode === null) {
        child.kill('SIGKILL');
        await once(child, 'exit');
      }
      await rm(dataDir, { recursive: true, force: true });
    }
  },
);
