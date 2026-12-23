/**
 * Measures the disk space and time a private host needs to start machines from images.
 *
 *   bun run test:image-storage [IMAGE...]      (default: alpine python)
 *
 * Needs KVM, network access and `cargo build -p nestlet-runtime --bins`. BIN_DIR selects other
 * binaries. The host uses its own directories, removed at the end, and never the user's.
 */
import { lstatSync, readdirSync } from 'node:fs';
import { mkdir, mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { root } from '../lib/root';

const images = Bun.argv.slice(2);
if (images.length === 0) images.push('alpine', 'python');
const bin = process.env.BIN_DIR ?? join(root, 'target/debug');

/** Allocated bytes below `dir`, counting a file with several links once. */
function allocated(dir: string, seen = new Set<number>()): number {
  let total = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    try {
      if (entry.isDirectory()) total += allocated(path, seen);
      else {
        const { ino, blocks } = lstatSync(path);
        if (!seen.has(ino)) total += blocks * 512;
        seen.add(ino);
      }
    } catch (error) {
      // The host removes files while they are being counted.
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    }
  }
  return total;
}

const mib = (bytes: number) => Math.round(bytes / 1024 ** 2);

async function measure(image: string) {
  // On /var/tmp, not /tmp: images are large and /tmp is often RAM.
  const dir = await mkdtemp('/var/tmp/nestlet-storage-');
  const env: Record<string, string | undefined> = { ...process.env, TMPDIR: dir };
  for (const name of ['DATA_HOME', 'CONFIG_HOME', 'CACHE_HOME', 'RUNTIME_DIR', 'STATE_HOME']) {
    env[`XDG_${name}`] = join(dir, name);
    await mkdir(join(dir, name), { mode: 0o700 });
  }
  const state = join(dir, 'STATE_HOME');
  const nestlet = async (...args: string[]) => {
    const child = Bun.spawn([join(bin, 'nestlet'), ...args], {
      env,
      stdin: 'ignore',
      stdout: 'ignore',
      stderr: 'pipe',
    });
    const stderr = await new Response(child.stderr).text();
    if ((await child.exited) !== 0) throw new Error(`nestlet ${args.join(' ')}: ${stderr}`);
  };
  const socket = join(dir, 'RUNTIME_DIR/nestlet/host.sock');
  const command = ['--host', socket, 'run', '--rm', image, 'true'];
  let host: Bun.Subprocess | undefined;
  try {
    await nestlet('daemon', 'install', '--user', '--no-units');
    host = Bun.spawn([join(bin, 'nestletd')], { env, stdout: 'ignore', stderr: 'inherit' });
    while (!(await Bun.file(socket).stat().catch(() => undefined))) {
      if (host.exitCode !== null) throw new Error('nestletd exited');
      await Bun.sleep(20);
    }

    let peak = 0;
    const sampler = setInterval(() => (peak = Math.max(peak, allocated(state))), 20);
    const first = performance.now();
    await nestlet(...command);
    const cached = performance.now();
    clearInterval(sampler);
    const kept = allocated(state);
    let cachedPeak = 0;
    const again = setInterval(() => (cachedPeak = Math.max(cachedPeak, allocated(state))), 20);
    await nestlet(...command);
    const end = performance.now();
    clearInterval(again);
    return {
      image,
      'first start (s)': ((cached - first) / 1000).toFixed(1),
      'peak (MiB)': mib(peak),
      'kept (MiB)': mib(kept),
      'next start (s)': ((end - cached) / 1000).toFixed(1),
      'next peak (MiB)': mib(cachedPeak),
    };
  } finally {
    host?.kill();
    await host?.exited;
    await rm(dir, { recursive: true, force: true });
  }
}

const rows = [];
for (const image of images) rows.push(await measure(image));
console.table(rows);
