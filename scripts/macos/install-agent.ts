// Install the Nestlet agent as a LaunchDaemon inside a macOS guest.
//
//   sudo install-agent <nestlet-agent binary> <dev.nestlet.agent.plist>
//
// `bun run macos:install-agent` compiles this file into a darwin-arm64 executable (the guest
// has no Bun); `bun run macos:build` copies it into the guest. Run it as root there, with both
// files copied there. It installs the binary at /usr/local/libexec/nestlet-agent and the plist
// in /Library/LaunchDaemons and prints the binary's SHA-256. It does not start the agent:
// launchd starts it at the next boot, with nobody logged in. The agent has no KeepAlive on
// purpose: the host accepts one control connection per boot, so a restarted agent could not
// be reached; the runtime treats the end of the control stream as the end of the guest session.
import { sha256File } from '../lib/hash';

const fail = (message: string, code = 1): never => {
  console.error(message);
  process.exit(code);
};
const [agent, plist, ...extra] = Bun.argv.slice(2);
if ((await Bun.$`id -u`.text()).trim() !== '0') fail('run as root');
if (!agent || !plist || extra.length)
  fail('usage: install-agent <nestlet-agent> <dev.nestlet.agent.plist>', 64);
for (const file of [agent, plist])
  if (!(await Bun.file(file).exists())) fail(`no such file: ${file}`);

const installed = '/usr/local/libexec/nestlet-agent';
const daemon = '/Library/LaunchDaemons/dev.nestlet.agent.plist';
const run = (cmd: string[]) => {
  const { exitCode } = Bun.spawnSync(cmd, { stdout: 'ignore', stderr: 'inherit' });
  if (exitCode) process.exit(exitCode ?? 1);
};
run(['install', '-d', '-o', 'root', '-g', 'wheel', '-m', '755', '/usr/local/libexec']);
run(['install', '-o', 'root', '-g', 'wheel', '-m', '755', agent, installed]);
run(['install', '-o', 'root', '-g', 'wheel', '-m', '644', plist, daemon]);
run(['plutil', '-lint', daemon]);
console.log(`${await sha256File(installed)}  ${installed}`);
