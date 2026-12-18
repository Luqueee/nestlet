// Runs the real host on a private store that disappears with it: `node host-in-store.mjs <host> <config>`.
// The config's `store` is the lab store; the disks it names (and NESTLET_SYSTEM_DISK_ID) are linked into the private one.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { readFile, writeFile } from 'node:fs/promises';
import { isRecord, parse } from './packed-support.mjs';
import { isolatedStore } from './real-support.mjs';

const [hostBin = '', configPath = ''] = process.argv.slice(2);
const config = parse(await readFile(configPath, 'utf8'));
if (!isRecord(config)) throw new Error('host.json is not an object');
const store = await isolatedStore(String(config['store']), [
  process.env['NESTLET_SYSTEM_DISK_ID'],
  isRecord(config['build']) ? String(config['build']['disk_id']) : undefined,
]);
await writeFile(configPath, JSON.stringify({ ...config, store: store.path }));
const host = spawn(hostBin, [configPath], {
  stdio: 'inherit',
  env: { ...process.env, TMPDIR: store.tmp },
});
for (const signal of /** @type {const} */ (['SIGTERM', 'SIGINT'])) {
  process.on(signal, () => {
    host.kill(signal);
  });
}
await once(host, 'exit');
await store.remove();
process.exit(host.exitCode ?? 1);
