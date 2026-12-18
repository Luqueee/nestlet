// Build a sealed macOS bundle from a restore image, on an Apple silicon Mac running macOS 27
// or later (the framework's first-boot provisioning needs it).
//
//   bun run macos:build --restore-image FILE.ipsw --agent nestlet-agent --output NEW-DIR \
//                       --user NAME --password-file FILE [--helper PATH] [--disk-gib N]
//
// Inputs you supply: a restore image (obtained from Apple, under their terms), the macOS
// nestlet-agent binary (cargo build --release -p nestlet-agent, on this Mac), and the name
// and password (in a file) of the administrator account the guest gets. Build the guest
// installer first with `bun run macos:install-agent`. Steps:
//   1. install: nestlet-vz-helper install creates the disk, auxiliary storage and hardware model.
//   2. provision: nestlet-vz-helper provision boots the guest once, with a graphics device and a
//      NAT network and no window, so the framework creates the account and turns Remote Login on.
//   3. agent: over SSH, the installer puts the agent and its LaunchDaemon in the guest.
//   4. shutdown the guest, then seal writes the manifest.
// The account, its password and Remote Login stay in the bundle's disk. Instances run by the
// runtime have no network device. On any failure the output directory is removed.
import {
  append,
  basename,
  chmod,
  dirname,
  isRegular,
  mkdirp,
  mkdtemp,
  realpath,
  rmrf,
  test,
} from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { exec, output } from '../lib/run';
import { seal } from './seal';

const here = import.meta.dir;
const installer = `${here}/dist/install-agent`;
const plist = `${here}/dev.nestlet.agent.plist`;

class Failure extends Error {}
const usage = (): never => {
  console.error(
    'usage: bun run macos:build --restore-image FILE --agent FILE --output NEW-DIR --user NAME --password-file FILE [--helper PATH] [--disk-gib N]',
  );
  process.exit(64);
};
const opts: Record<string, string> = {
  '--helper': `${root}/helpers/vz/.build/release/nestlet-vz-helper`,
  '--disk-gib': '64',
};
const args = Bun.argv.slice(2);
for (let i = 0; i < args.length; i += 2) {
  if (
    args[i + 1] === undefined ||
    ![
      '--restore-image',
      '--agent',
      '--output',
      '--user',
      '--password-file',
      '--helper',
      '--disk-gib',
    ].includes(args[i])
  )
    usage();
  opts[args[i]] = args[i + 1];
}
const user = opts['--user'];
if (!(
  opts['--restore-image'] &&
  opts['--agent'] &&
  opts['--output'] &&
  user &&
  opts['--password-file']
))
  usage();
if ((await output(['uname', '-s'])) !== 'Darwin' || (await output(['uname', '-m'])) !== 'arm64') {
  console.error('needs an Apple silicon Mac');
  process.exit(1);
}
const die = (message: string): never => {
  console.error(message);
  process.exit(1);
};
const helper = opts['--helper'];
for (const file of [
  opts['--restore-image'],
  opts['--agent'],
  opts['--password-file'],
  helper,
  installer,
  plist,
]) {
  if (!(await Bun.file(file).exists()))
    die(
      `no such file: ${file}${file === installer ? ' (build it with: bun run macos:install-agent)' : ''}`,
    );
}
if (!(await test('-x', helper)))
  die(`helper is not executable: ${helper} (build it with helpers/vz/build.sh)`);
if ((await Bun.file(opts['--output']).exists()) || (await test('-e', opts['--output'])))
  die(`${opts['--output']} already exists`);
const absolute = async (p: string) => `${await realpath(dirname(p))}/${basename(p)}`;
const restore = await absolute(opts['--restore-image']);
const pwfile = await absolute(opts['--password-file']);
const agent = await absolute(opts['--agent']);
await mkdirp(dirname(opts['--output']) || '.');
const bundle = await absolute(opts['--output']);

function fail(message: string): never {
  throw new Failure(message);
}

const work = await mkdtemp();
let helperProc: ReturnType<typeof Bun.spawn> | undefined;
let ok = false;
async function cleanup(): Promise<void> {
  helperProc?.kill();
  await rmrf(work);
  if (!ok) {
    await rmrf(bundle);
    console.error(`failed; removed ${bundle}`);
  }
}
for (const [signal, code] of [
  ['SIGINT', 130],
  ['SIGTERM', 143],
] as const) {
  process.on(signal, async () => {
    await cleanup();
    process.exit(code);
  });
}

await Bun.write(`${work}/askpass`, `#!/bin/sh\ncat "${pwfile}"\n`);
await chmod('700', `${work}/askpass`);
const sshOptions = [
  '-o',
  'StrictHostKeyChecking=no',
  '-o',
  'UserKnownHostsFile=/dev/null',
  '-o',
  'LogLevel=ERROR',
  '-o',
  'PubkeyAuthentication=no',
  '-o',
  'PreferredAuthentications=password,keyboard-interactive',
  '-o',
  'ConnectTimeout=5',
];
const askpass = { SSH_ASKPASS: `${work}/askpass`, SSH_ASKPASS_REQUIRE: 'force', DISPLAY: ':0' };
const passwordFile = () => Bun.file(pwfile);
let ip = '';
const guestSsh = (command: string, o: Parameters<typeof exec>[1] = {}) =>
  exec(['ssh', ...sshOptions, `${user}@${ip}`, command], { env: askpass, ...o });
const alive = () => helperProc !== undefined && helperProc.exitCode === null;
const earlyExit = async (): Promise<never> => {
  console.error((await Bun.file(`${work}/provision.log`).text()).replace(/\n$/, ''));
  return fail('provision exited early');
};

try {
  console.log('1/4 install (several minutes)');
  const install = Bun.spawn(
    [
      helper,
      'install',
      '--restore-image',
      restore,
      '--output',
      bundle,
      '--disk-gib',
      opts['--disk-gib'],
    ],
    { stdout: 'pipe', stderr: 'pipe' },
  );
  const tee = async (stream: ReadableStream<Uint8Array>) => {
    for await (const chunk of stream) {
      Bun.stderr.write(chunk);
      await append(`${work}/install.log`, new TextDecoder().decode(chunk));
    }
  };
  await Bun.write(`${work}/install.log`, '');
  await Promise.all([tee(install.stdout), tee(install.stderr), install.exited]);
  if (install.exitCode) fail(`install exited with ${install.exitCode}`);
  const builds = [
    ...(await Bun.file(`${work}/install.log`).text()).matchAll(
      /installed macOS ([A-Za-z0-9._-]*) into /g,
    ),
  ];
  const build = builds.at(-1)?.[1];
  if (!build) fail('install did not report the macOS build');

  console.log(`2/4 provision the account ${user} (first boot)`);
  helperProc = Bun.spawn(
    [helper, 'provision', '--bundle', bundle, '--user', user, '--password-file', pwfile],
    { stdout: 'inherit', stderr: Bun.file(`${work}/provision.log`) },
  );
  let mac = '';
  for (let i = 0; i < 60; i++) {
    mac =
      (
        await Bun.file(`${work}/provision.log`)
          .text()
          .catch(() => '')
      ).match(/guest MAC ([0-9a-f:]*)$/m)?.[1] ?? '';
    if (mac) break;
    if (!alive()) await earlyExit();
    await Bun.sleep(1000);
  }
  if (!mac) fail('the helper did not report the guest MAC');
  // The lease file strips leading zeros from each octet.
  const leaseMac = mac
    .split(':')
    .map((o) => o.replace(/^0/, ''))
    .join(':');
  for (let i = 0; i < 90; i++) {
    ip = await leaseIp(leaseMac);
    if (ip) break;
    if (!alive()) await earlyExit();
    await Bun.sleep(5000);
  }
  if (!ip) fail(`no DHCP lease for ${mac}`);
  console.log(`    guest ${ip} (${mac}); waiting for SSH`);
  let ready = false;
  for (let i = 0; i < 90; i++) {
    if (!(await guestSsh('true', { stdin: 'ignore', stderr: 'ignore' })).status) {
      ready = true;
      break;
    }
    if (!alive()) fail('provision exited early');
    await Bun.sleep(5000);
  }
  if (!ready) fail(`SSH to ${user}@${ip} did not come up`);

  console.log('3/4 install the agent');
  const copy = await exec(['scp', ...sshOptions, agent, installer, plist, `${user}@${ip}:/tmp/`], {
    env: askpass,
  });
  if (copy.status) fail(`scp exited with ${copy.status}`);
  const installed = await guestSsh(
    `chmod +x /tmp/install-agent && sudo -S -p '' /tmp/install-agent /tmp/${basename(agent)} /tmp/dev.nestlet.agent.plist`,
    { stdin: passwordFile(), stdout: 'pipe' },
  );
  if (installed.status) fail(`agent installation exited with ${installed.status}`);
  const expected = await sha256File(agent);
  const agentSha = installed.stdout.trim().split('\n').at(-1)?.split(/\s+/)[0] ?? '';
  if (agentSha !== expected) fail(`installed agent digest ${agentSha} differs from ${expected}`);

  console.log('4/4 shut the guest down and seal');
  await guestSsh("sudo -S -p '' sh -c 'sync; shutdown -h now'", { stdin: passwordFile() });
  for (let i = 0; i < 60 && alive(); i++) await Bun.sleep(2000);
  if (alive()) fail('the guest did not shut down');
  const status = await helperProc!.exited;
  helperProc = undefined;
  if (status) fail(`provision helper exited with ${status}`);
  await seal(bundle, build, agentSha);
  ok = true;
  console.log(`bundle ready: ${bundle} (macOS ${build}, agent ${agentSha})`);
} catch (error) {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
} finally {
  await cleanup();
}

async function leaseIp(mac: string): Promise<string> {
  let current = '';
  let found = '';
  const text = await Bun.file('/var/db/dhcpd_leases')
    .text()
    .catch(() => '');
  for (const line of text.split('\n')) {
    if (line.includes('ip_address=')) current = line.split('=')[1];
    if (line.includes('hw_address=') && line.split('=')[1].replace(/^1,/, '') === mac)
      found = current;
  }
  return found;
}
