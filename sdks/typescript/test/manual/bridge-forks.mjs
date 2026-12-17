// Real-guest check of forks attached to a bridge with DHCP (task 5.4 of
// design-typescript-machine-sdk): three concurrent forks of one source, each on br0 with DHCP,
// one with its own CPU and memory, get distinct MACs and distinct leases from dnsmasq; a bridged
// machine cannot be forked; the children keep their addresses after the source is destroyed.
// Run through bridge-forks.sh, which provides the namespace, the bridge and the preload library.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Network } from '../../dist/index.js';
import { realClient, run } from '../support/real-support.mjs';

const env = (name) => {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set`);
  return value;
};
const lab = {
  hostBin: env('NESTLET_HOST_BIN'),
  kernel: env('NESTLET_KERNEL'),
  initramfs: env('NESTLET_INITRAMFS'),
  bootImage: env('NESTLET_BOOT_IMAGE'),
  blankDisk: env('NESTLET_BLANK_DISK'),
  cacheDir: env('NESTLET_CACHE_DIR'),
  imageDir: env('NESTLET_IMAGE_DIR'),
  systemDiskStore: env('NESTLET_SYSTEM_DISK_STORE'),
  systemDiskId: env('NESTLET_SYSTEM_DISK_ID'),
  ovmfCode: env('NESTLET_OVMF_CODE'),
  ovmfVars: env('NESTLET_OVMF_VARS'),
};
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'bridge-forks-'));
const leases = path.join(work, 'leases');
const dnsmasq = spawn(
  'dnsmasq',
  [
    '--keep-in-foreground',
    '--user=root',
    '--conf-file=/dev/null',
    '--interface=br0',
    '--bind-interfaces',
    '--except-interface=lo',
    '--port=0',
    `--dhcp-leasefile=${leases}`,
    `--pid-file=${path.join(work, 'dnsmasq.pid')}`,
    '--dhcp-range=192.168.78.100,192.168.78.150,255.255.255.0,2m',
    '--dhcp-option=option:router,192.168.78.1',
    '--dhcp-authoritative',
    `--log-facility=${path.join(work, 'dnsmasq.log')}`,
  ],
  { stdio: 'ignore', env: { ...process.env, LD_PRELOAD: env('BRIDGE_FORKS_PRELOAD') } },
);
const dnsmasqExited = new Promise((resolve) => dnsmasq.once('exit', resolve));
const mac = (/** @type {import('../../dist/index.js').Machine} */ machine) =>
  run(machine, 'cat /sys/class/net/$(ls /sys/class/net | grep -E "^(en|eth)" | head -1)/address');
const dhcp = () => Network.bridge('br0').dhcp();

let failed = false;
// One more place than the source and its three children, so the bridged fork is refused for being
// bridged, not for the limit.
const client = realClient(lab, 5, { bridges: ['br0'] });
try {
  const disk = await client.machines.openDisk(lab.systemDiskId);
  const source = await client.machines.builder().system(disk).cpus(2).memoryMiB(1024).start();
  await run(source, 'echo source > /root/marker && sync');
  const children = await Promise.all([
    source.fork({ name: 'bridged-a', network: dhcp() }),
    source.fork({ name: 'bridged-b', network: dhcp(), cpus: 1, memoryMiB: 512 }),
    source.fork({ network: dhcp() }),
  ]);
  const seen = [];
  for (const child of children) {
    await child.refresh();
    assert.equal(child.network?.state, 'configured', JSON.stringify(child.network));
    assert.match(child.network.address ?? '', /^192\.168\.78\.1[0-5][0-9]$/);
    assert.equal(await run(child, 'cat /root/marker'), 'source');
    seen.push({ address: child.network.address, mac: await mac(child) });
  }
  assert.equal(await run(children[1], 'nproc'), '1');
  assert.equal(new Set(seen.map((s) => s.mac)).size, 3, `MACs collide: ${JSON.stringify(seen)}`);
  assert.equal(
    new Set(seen.map((s) => s.address)).size,
    3,
    `addresses collide: ${JSON.stringify(seen)}`,
  );
  const table = fs.readFileSync(leases, 'utf8');
  for (const { address, mac: m } of seen) {
    assert.ok(
      table.includes(`${m} ${address}`),
      `no dnsmasq lease of ${address} to ${m}:\n${table}`,
    );
  }
  await assert.rejects(children[0].fork(), { kind: 'failed-precondition' });
  await source.destroy();
  for (const [i, child] of children.entries()) {
    await child.refresh();
    assert.equal(child.network?.address, seen[i].address);
    assert.equal(await run(child, 'cat /root/marker'), 'source');
  }
  console.log(`PASS bridge forks: ${JSON.stringify(seen)}`);
} catch (error) {
  failed = true;
  console.log(`FAIL bridge forks: ${error?.stack ?? error}`);
} finally {
  await client.close();
  dnsmasq.kill('SIGTERM');
  await dnsmasqExited;
  console.log(`logs in ${work}`);
}
process.exit(failed ? 1 : 0);
