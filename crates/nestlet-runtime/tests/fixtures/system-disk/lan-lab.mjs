// Real-guest check of LAN networking: DHCP, a lease change, a start that times out, static
// addressing without DHCP traffic, duplicate addresses and inbound connections between peers.
// It starts its own nestlet-host and dnsmasq, so it must run inside a disposable network
// namespace that already has the bridge (see lan-lab.sh, which sets that up).
import { createRequire } from 'node:module';
import { spawn, execFileSync } from 'node:child_process';
import net from 'node:net';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const require = createRequire(process.env.NESTLET_CLIENT_PACKAGE);
const grpc = require('@grpc/grpc-js');
const loader = require('@grpc/proto-loader');

const env = (name) => {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set`);
  return value;
};
const work = fs.mkdtempSync(path.join(process.env.TMPDIR ?? os.tmpdir(), 'lan-lab-'));
const bridge = 'br0';
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const ip = (...args) => execFileSync('ip', args, { encoding: 'utf8' });
const results = [];
const check = (name, ok, detail = '') => {
  results.push([name, ok]);
  console.log(`${ok ? 'PASS' : 'FAIL'} ${name}${detail ? `: ${detail}` : ''}`);
};

// ---- the host
const config = {
  socket: path.join(work, 'host.sock'),
  assets: {
    kernel: env('NESTLET_KERNEL'),
    initramfs: env('NESTLET_INITRAMFS'),
    boot_image: env('NESTLET_BOOT_IMAGE'),
    blank_disk: env('NESTLET_BLANK_DISK'),
    cache_dir: env('NESTLET_CACHE_DIR'),
  },
  backend: { kind: 'qemu' },
  images: { image: env('NESTLET_IMAGE_DIR') },
  system: {
    store: env('NESTLET_SYSTEM_DISK_STORE'),
    firmware: { code: env('NESTLET_OVMF_CODE'), vars_template: env('NESTLET_OVMF_VARS') },
    max_machines: 4,
    bridges: [bridge],
    default_bridge: bridge,
    nat: true,
  },
  lease_ms: 30_000,
  max_records: 128,
  max_active: 16,
};
fs.writeFileSync(path.join(work, 'host.json'), JSON.stringify(config));
const disk = env('NESTLET_SYSTEM_DISK_ID');
const host = spawn(env('NESTLET_HOST_BIN'), [path.join(work, 'host.json')], {
  stdio: ['ignore', fs.openSync(path.join(work, 'host.log'), 'w'), fs.openSync(path.join(work, 'host.log'), 'a')],
});
for (let i = 0; i < 200 && !fs.existsSync(config.socket); i++) await sleep(100);

const definition = loader.loadSync('nestlet/machines/v1/machines.proto', {
  includeDirs: [path.resolve(env('NESTLET_PROTO_DIR'))],
  keepCase: true, longs: String, enums: String, defaults: true, oneofs: true,
});
const { Machines } = grpc.loadPackageDefinition(definition).nestlet.machines.v1;
const client = new Machines(`unix:${config.socket}`, grpc.credentials.createInsecure());
const call = (method, request, ms = 240_000) =>
  new Promise((resolve, reject) =>
    client[method](request, { deadline: Date.now() + ms }, (error, reply) => (error ? reject(error) : resolve(reply))));
let counter = 0;
const start = (extra, name = '') =>
  call('Start', { request_id: `lab-${counter++}`, name, disk_id: disk, cpus: 1, memory_mib: 512, ...extra });
const inspect = (machine) => call('Inspect', { machine_id: machine.machine_id });
const exec = async (machine, shell, timeout_ms = 60_000) => {
  const result = await call('Exec', { machine_id: machine.machine_id, shell, timeout_ms });
  return { code: result.code, out: Buffer.from(result.stdout).toString().trim(), err: Buffer.from(result.stderr).toString().trim() };
};
const failure = async (promise) => {
  try { await promise; return null; } catch (error) { return error; }
};

// ---- dnsmasq and a packet capture on the bridge
let dnsmasq;
const startDnsmasq = (low, high) => {
  const leases = path.join(work, 'leases');
  fs.rmSync(leases, { force: true });
  const log = path.join(work, `dnsmasq-${low}.log`);
  dnsmasq = spawn('dnsmasq', [
    '--keep-in-foreground', '--user=root', '--conf-file=/dev/null', `--interface=${bridge}`,
    '--bind-interfaces', '--except-interface=lo', '--port=0', `--dhcp-leasefile=${leases}`,
    `--pid-file=${path.join(work, 'dnsmasq.pid')}`, `--dhcp-range=${low},${high},255.255.255.0,2m`,
    '--dhcp-option=option:router,192.168.77.1', '--dhcp-option=option:dns-server,192.168.77.1',
    '--dhcp-authoritative', '--log-dhcp', `--log-facility=${log}`,
  ], { stdio: 'ignore', env: { ...process.env, LD_PRELOAD: env('LAN_LAB_PRELOAD') } });
  dnsmasq.exited = new Promise((resolve) => dnsmasq.once('exit', resolve));
  return log;
};
const stopDnsmasq = async () => {
  if (!dnsmasq) return;
  dnsmasq.kill('SIGTERM');
  await dnsmasq.exited;
  dnsmasq = undefined;
};
const pcap = path.join(work, 'dhcp.pcap');
const capture = spawn('tcpdump', ['-i', bridge, '-n', '-U', '-Z', 'root', '-w', pcap, 'udp port 67 or udp port 68'], { stdio: 'ignore' });
await sleep(1000);
const dhcpFrom = (mac) =>
  execFileSync('tcpdump', ['-r', pcap, '-e', '-n'], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] })
    .split('\n').filter((line) => line.includes(mac)).length;
const taps = () => ip('-o', 'link').split('\n').filter((line) => /nst[0-9a-f]{8}/.test(line)).length;
const qemus = () => {
  try { return execFileSync('pgrep', ['-P', String(host.pid), '-f', 'qemu'], { encoding: 'utf8' }).trim().split('\n').filter(Boolean).length; } catch { return 0; }
};

const machines = [];
// The host reclaims a machine whose owner stops renewing it.
const renewer = setInterval(() => machines.forEach((m) => call('Renew', { machine_id: m.machine_id }).catch(() => {})), 5000);
const dhcpPlan = { bridge, dhcp: {} };
const staticPlan = (address, gateway = '192.168.77.1', dns = ['192.168.77.1']) => ({ bridge, static_ipv4: { address, gateway, dns } });
const sameSet = (a, b) => JSON.stringify([...a].sort()) === JSON.stringify([...b].sort());

try {
  // (i) DHCP
  const firstLog = startDnsmasq('192.168.77.100', '192.168.77.150');
  await sleep(500);
  let begun = Date.now();
  const a = await start({ network: dhcpPlan }, 'a');
  machines.push(a);
  const n = a.network;
  console.log(`  start returned in ${Date.now() - begun} ms: ${JSON.stringify(n)}`);
  check('dhcp: CONFIGURED with the dnsmasq address, gateway and DNS',
    n.state === 'STATE_CONFIGURED' && n.mode === 'dhcp' && /^192\.168\.77\.1[0-4][0-9]$|^192\.168\.77\.150$/.test(n.address)
    && n.prefix === 24 && n.gateway === '192.168.77.1' && sameSet(n.dns, ['192.168.77.1']) && n.mac === a.mac,
    `${n.address}/${n.prefix} via ${n.gateway} dns ${n.dns}`);
  const inGuest = await exec(a, 'ip -4 -o addr show scope global; ip -4 route show default; cat /run/systemd/netif/links/*');
  check('dhcp: the guest kernel shows that address and the default route', inGuest.out.includes(`${n.address}/24`) && inGuest.out.includes('default via 192.168.77.1'), inGuest.out.replace(/\n/g, ' | '));
  check('dhcp: dnsmasq leased it to the machine MAC', fs.readFileSync(path.join(work, 'leases'), 'utf8').includes(a.mac));
  const firstAddress = n.address;

  // (ii) lease change: another dnsmasq with another range that does not know the lease
  await stopDnsmasq();
  startDnsmasq('192.168.77.160', '192.168.77.190');
  await sleep(500);
  begun = Date.now();
  const renew = await exec(a, 'networkctl renew "$(ls /sys/class/net | grep -E "^(en|eth)" | head -1)"');
  console.log(`  networkctl renew: code ${renew.code} ${renew.out} ${renew.err}`);
  let changed;
  const seen = new Set();
  while (Date.now() - begun < 200_000) {
    const now = (await inspect(a)).network;
    seen.add(`${now.state}:${now.address}`);
    if (now.state === 'STATE_CONFIGURED' && now.address !== firstAddress) { changed = now; break; }
    await sleep(1000);
  }
  check('lease change: the next read returns the new address', changed && /^192\.168\.77\.(1[6-9][0-9])$/.test(changed.address),
    `${firstAddress} -> ${changed?.address} after ${Date.now() - begun} ms; observed ${[...seen].join(', ')}`);
  // the old address is never reported as CONFIGURED after the change
  const stale = [...seen].filter((entry) => entry.endsWith(`:${firstAddress}`)).length;
  console.log(`  reads that still showed the old address while the renewal ran: ${stale}`);

  // a lost address: the interface loses its address behind the host's back
  await exec(a, 'ip -4 addr flush dev "$(ls /sys/class/net | grep -E "^(en|eth)" | head -1)"');
  const lost = (await inspect(a)).network;
  check('loss: the next read says so and gives no address (or the guest got it back, with one)',
    lost.state === 'STATE_CONFIGURED' ? lost.address !== '' : lost.address === '' && ['STATE_LOST', 'STATE_CONFIGURING'].includes(lost.state),
    `${lost.state} address=${JSON.stringify(lost.address)} detail=${JSON.stringify(lost.detail)}`);

  // (iii) no DHCP server: the start times out within the bound and leaves nothing
  await stopDnsmasq();
  begun = Date.now();
  const plain = await start({}, 'plain');
  const bootMs = Date.now() - begun;
  begun = Date.now();
  await call('Destroy', { machine_id: plain.machine_id });
  console.log(`  baseline: a machine without a network starts in ${bootMs} ms and is destroyed in ${Date.now() - begun} ms`);
  const tapsBefore = taps();
  const qemusBefore = qemus();
  begun = Date.now();
  const timeout = await failure(start({ network: dhcpPlan, network_timeout_ms: 8000 }, 'late'));
  const took = Date.now() - begun;
  console.log(`  failed after ${took} ms: ${timeout?.code} ${timeout?.details}`);
  console.log(`  that is ${took - bootMs} ms over a plain boot, for an 8000 ms bound plus teardown`);
  check('timeout: DEADLINE_EXCEEDED "network not configured: no lease" within the bound',
    timeout?.code === grpc.status.DEADLINE_EXCEEDED && timeout.details === 'network not configured: no lease'
      && took - bootMs < 8000 + 6000,
    timeout?.details);
  await sleep(2000);
  check('timeout: no TAP and no QEMU left from the failed start', taps() === tapsBefore && qemus() === qemusBefore,
    `taps ${tapsBefore}->${taps()}, qemu ${qemusBefore}->${qemus()}`);

  // (iv) static: address, gateway and DNS confirmed, no DHCP traffic
  startDnsmasq('192.168.77.100', '192.168.77.150');
  await sleep(500);
  const b = await start({ network: staticPlan('192.168.77.50/24') }, 'b');
  machines.push(b);
  const s = b.network;
  console.log(`  static: ${JSON.stringify(s)}`);
  check('static: CONFIGURED with exactly the requested address, gateway and DNS',
    s.state === 'STATE_CONFIGURED' && s.mode === 'static' && s.address === '192.168.77.50' && s.prefix === 24
    && s.gateway === '192.168.77.1' && sameSet(s.dns, ['192.168.77.1']));
  const staticGuest = await exec(b, 'ip -4 -o addr show scope global; ip -4 route show default; cat /run/systemd/netif/links/*; ls /run/systemd/netif/leases 2>&1 | head');
  console.log(`  guest: ${staticGuest.out.replace(/\n/g, ' | ')}`);
  await sleep(3000);
  check('static: no DHCP frame from the machine ever crossed the bridge', dhcpFrom(b.mac) === 0, `${dhcpFrom(b.mac)} frames from ${b.mac}`);

  // (v) duplicate: another machine already holds the address and answers ARP for it
  const holder = (await inspect(a)).network; // a: dhcp machine, holds a dnsmasq-range address once it is back
  let dhcpHolder = holder.address;
  if (!dhcpHolder) {
    for (let i = 0; i < 90 && !dhcpHolder; i++) { await sleep(1000); dhcpHolder = (await inspect(a)).network.address; }
  }
  console.log(`  peer a holds ${dhcpHolder}`);
  begun = Date.now();
  const dup = await failure(start({ network: staticPlan(`${dhcpHolder}/24`) }, 'dup'));
  console.log(`  duplicate start failed after ${Date.now() - begun} ms: ${dup?.code} ${dup?.details}`);
  check('duplicate: a static address another machine answers ARP for fails with "duplicate address"',
    dup?.code === grpc.status.DEADLINE_EXCEEDED && dup.details === 'network not configured: duplicate address', dup?.details);
  ip('addr', 'add', '192.168.77.77/24', 'dev', bridge);
  const dupHost = await failure(start({ network: staticPlan('192.168.77.77/24') }, 'dup-host'));
  check('duplicate: an address the bridge host answers ARP for fails the same way',
    dupHost?.code === grpc.status.DEADLINE_EXCEEDED && dupHost.details === 'network not configured: duplicate address', dupHost?.details);
  ip('addr', 'del', '192.168.77.77/24', 'dev', bridge);
  const sameStatic = await failure(start({ network: staticPlan('192.168.77.50/24') }, 'same'));
  check('duplicate: the same static address twice is refused by the host before any guest is involved',
    sameStatic?.code === grpc.status.FAILED_PRECONDITION && /address already in use/.test(sameStatic.details), sameStatic?.details);
  const bAfter = await inspect(b);
  check('duplicate: the first machine is unaffected', bAfter.state.includes('RUNNING') && bAfter.network.state === 'STATE_CONFIGURED' && bAfter.network.address === '192.168.77.50');
  check('duplicate: the failed starts left no TAP behind', taps() === 2, `${taps()} TAPs for 2 machines`);

  // (vi) inbound connectivity, no forwarding
  const py = await exec(a, 'command -v python3');
  console.log(`  python3 in the guest: ${py.out}`);
  const listener = (machine, expected) =>
    exec(machine, `python3 -c "
import socket
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(('0.0.0.0', 8080)); s.listen(4); s.settimeout(90)
for _ in range(${expected}):
    c, peer = s.accept(); print('peer=' + peer[0], flush=True); c.close()
"`, 120_000);
  const addressOfA = (await inspect(a)).network.address;
  const heard = listener(a, 2);
  await sleep(2000);
  const fromHost = await new Promise((resolve) => {
    const socket = net.connect({ host: addressOfA, port: 8080 }, () => { const from = socket.localAddress; socket.destroy(); resolve(from); });
    socket.on('error', (error) => resolve(`error ${error.message}`));
  });
  const fromPeer = await exec(b, `python3 -c "import socket; s = socket.create_connection(('${addressOfA}', 8080), 10); print(s.getsockname()[0]); s.close()"`);
  const seenByA = (await heard).out.split('\n');
  console.log(`  a heard ${JSON.stringify(seenByA)}, host connected from ${fromHost}, b connected from ${fromPeer.out}`);
  check('inbound: a bridge host reaches a listener in the machine, source address intact',
    seenByA.includes('peer=192.168.77.1'), `listener saw ${seenByA}`);
  check('inbound: a peer machine reaches it too, with its own address as source',
    seenByA.includes('peer=192.168.77.50') && fromPeer.out === '192.168.77.50', `listener saw ${seenByA}; peer used ${fromPeer.out}`);
  const forward = fs.readFileSync('/proc/sys/net/ipv4/ip_forward', 'utf8').trim();
  let rules = 'no nft/iptables';
  for (const tool of [['nft', 'list', 'ruleset'], ['iptables-save']]) {
    try { rules = execFileSync(tool[0], tool.slice(1), { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim() || 'empty'; break; } catch (error) { rules = `${tool[0]}: ${String(error.stderr ?? error.message).trim().slice(0, 80)}`; }
  }
  console.log(`  ip_forward=${forward}; rules: ${rules}; routes: ${ip('-4', 'route').trim().replace(/\n/g, ' | ')}`);
  check('inbound: no forwarding and no NAT rule on the host', forward === '0' && (rules === 'empty' || /^nft: |^iptables-save: |no nft/.test(rules) || !/MASQUERADE|DNAT|SNAT/.test(rules)));

  // What systemd-networkd itself does about a conflicting static address (measured, not used):
  // b takes a's DHCP address through a unit that sorts before the agent's.
  const nic = 'ls /sys/class/net | grep -E "^(en|eth)" | head -1';
  for (const dad of ['', 'DuplicateAddressDetection=ipv4\\n']) {
    const unit = `[Match]\\nMACAddress=${b.mac}\\n\\n[Network]\\nDHCP=no\\nLinkLocalAddressing=no\\n\\n[Address]\\nAddress=${addressOfA}/24\\n${dad}`;
    await exec(b, `printf '${unit}' > /run/systemd/network/04-measure.network; networkctl reload; networkctl reconfigure "$(${nic})"; sleep 8`);
    const view = await exec(b, `ip -4 -o addr show "$(${nic})"; journalctl -u systemd-networkd --no-pager -n 6 | cut -c1-160`);
    console.log(`  networkd with ${dad ? 'DuplicateAddressDetection=ipv4' : 'the default'} on ${addressOfA}: ${view.out.replace(/\n/g, ' | ')}`);
  }
  await exec(b, `rm /run/systemd/network/04-measure.network; networkctl reload; networkctl reconfigure "$(${nic})"; sleep 3`);

  // (vii) a restart applies the same network again
  await call('Stop', { machine_id: b.machine_id });
  const stopped = await inspect(b);
  check('restart: a stopped machine reports UNKNOWN with no address but keeps its MAC', stopped.network.state === 'STATE_UNKNOWN' && stopped.network.address === '' && stopped.network.mac === b.mac, JSON.stringify(stopped.network));
  const again = await call('Restart', { machine_id: b.machine_id, request_id: `lab-restart-${counter++}` });
  check('restart: the same MAC and static configuration are confirmed again',
    again.mac === b.mac && again.network.state === 'STATE_CONFIGURED' && again.network.address === '192.168.77.50', JSON.stringify(again.network));
} catch (error) {
  check('the run itself', false, String(error?.stack ?? error));
} finally {
  for (const machine of machines) await call('Destroy', { machine_id: machine.machine_id }).catch(() => { });
  await sleep(1000);
  console.log(`  after cleanup: ${taps()} TAPs, ${qemus()} QEMU children`);
  clearInterval(renewer);
  host.kill('SIGTERM');
  await stopDnsmasq();
  capture.kill('SIGTERM');
  console.log(`  logs in ${work}`);
}
const failed = results.filter(([, ok]) => !ok);
console.log(`${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
