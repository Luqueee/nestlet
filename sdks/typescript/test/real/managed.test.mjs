import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { access, mkdtemp, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nodeTest } from 'tinfra/node-test';
import t from '#project';
import { hostConfig } from '../support/real-support.mjs';

const test = t.test(nodeTest);

/**
 * Runs `start` with `XDG_DATA_HOME` pointing at a directory with no install.
 * @template T
 * @param {string} dir
 * @param {() => Promise<T>} start
 */
async function withoutInstall(dir, start) {
  const installed = process.env.XDG_DATA_HOME;
  process.env.XDG_DATA_HOME = join(dir, 'no-install');
  try {
    return await start();
  } finally {
    process.env.XDG_DATA_HOME = installed;
  }
}

/** @param {string} dir */
async function hostSockets(dir) {
  return (
    await Promise.all(
      (await readdir(dir)).map(async (name) => {
        const socket = join(dir, name, 'host.sock');
        try {
          await access(socket);
          return socket;
        } catch {
          return undefined;
        }
      }),
    )
  ).filter((socket) => socket !== undefined);
}

/**
 * @param {import('node:child_process').ChildProcess | undefined} child
 * @param {Promise<number | null> | undefined} exited
 */
async function stopChild(child, exited) {
  if (child && child.exitCode === null && exited) {
    child.stdin?.end('stop');
    await exited;
  }
}

test(
  'managed hosts boot images independently against one real store',
  { needs: ['lab', 'ociArchive', 'qemus'] },
  async ({ lab, ociArchive, qemus }) => {
    const { HostSetupError, Image, Machine, Volume, createNestletClient } =
      await import('../../dist/index.js');
    const dir = await mkdtemp(join(lab.cacheDir, 'managed-test-'));
    const executable = join(dir, 'nestlet-host');
    const profile = join(dir, 'host.json');
    const script = join(dir, 'child.mjs');
    const config = hostConfig(lab, join(dir, 'unused.sock'), 2);
    delete config.socket;
    const names = ['PATH', 'TMPDIR', 'NESTLET_CONFIG', 'NESTLET_SOCKET'];
    const saved = new Map(names.map((name) => [name, process.env[name]]));
    let machine;
    let volume;
    let child;
    /** @type {Promise<number | null> | undefined} */
    let childExit;
    let attached;
    let attachedMachine;
    let clean = false;
    try {
      await symlink(lab.hostBin, executable);
      await writeFile(profile, JSON.stringify(config));
      process.env.PATH = `${dir}:${process.env.PATH}`;
      process.env.TMPDIR = dir;
      process.env.NESTLET_CONFIG = profile;
      delete process.env.NESTLET_SOCKET;
      const image = await Image.load(ociArchive);
      await assert.rejects(
        withoutInstall(dir, () => Machine.start(image)),
        (error) => error instanceof HostSetupError && /nestlet setup/.test(error.message),
      );
      machine = await Machine.start(image);
      const volumeName = `managed-${randomUUID().slice(0, 8)}`;
      volume = await Volume.create(volumeName, '16MiB');
      const result = await machine.exec(['/workload', 'context']);
      assert.equal(result.exitCode, 0);
      const module = fileURLToPath(new URL('../../dist/index.js', import.meta.url));
      await writeFile(
        script,
        `import { Machine, Volume } from ${JSON.stringify(module)};\nconst machine = await Machine.start({ image: ${JSON.stringify(image.digest)} });\nlet conflict = false;\ntry { await Volume.create(${JSON.stringify(volumeName)}, '16MiB'); } catch (error) { if (error.kind !== 'already-exists') throw error; conflict = true; }\nif (!conflict) throw new Error('duplicate volume was accepted');\nconsole.log('ready');\nawait new Promise(resolve => process.stdin.once('data', resolve));\nawait machine.destroy();\n`,
      );
      child = spawn(process.execPath, [script], { stdio: ['pipe', 'pipe', 'pipe'] });
      child.stdin.on('error', () => {});
      let stderr = '';
      child.stderr.setEncoding('utf8');
      child.stderr.on('data', (text) => {
        stderr += text;
      });
      childExit = new Promise((resolve, reject) => {
        child.once('error', reject);
        child.once('exit', resolve);
      });
      const ready = await Promise.race([
        once(child.stdout, 'data', { signal: AbortSignal.timeout(120_000) }).then(([data]) =>
          String(data),
        ),
        childExit.then((code) => {
          throw new Error(`child exited ${code}: ${stderr}`);
        }),
      ]);
      assert.match(ready, /ready/);
      const sockets = await hostSockets(dir);
      assert.equal(sockets.length, 2);
      attached = createNestletClient({ socketPath: sockets[0] });
      attachedMachine = await attached.machines.builder().image(image).start();
      await attachedMachine.destroy();
      attachedMachine = undefined;
      await attached.close();
      attached = undefined;
      await access(sockets[0]);
      assert.equal((await machine.exec(['/workload', 'context'])).exitCode, 0);
      child.stdin.end('stop');
      const code = await childExit;
      assert.equal(code, 0, stderr);
      await Volume.remove(volume);
      volume = undefined;
      await machine.destroy();
      machine = undefined;
      assert.equal(qemus.count(), 0);
      clean = true;
    } finally {
      if (attachedMachine) await attachedMachine.destroy();
      if (attached) await attached.close();
      await stopChild(child, childExit);
      if (volume) await Volume.remove(volume);
      if (machine) await machine.destroy();
      for (const [name, value] of saved) {
        if (value === undefined) delete process.env[name];
        else process.env[name] = value;
      }
      if (clean) await rm(dir, { recursive: true, force: true });
      else console.error(`Retained managed test directory: ${dir}`);
    }
  },
);
