// Real QEMU/KVM verification: runs the ignored real-guest cases and fails on any missing
// prerequisite, skip, timeout, failure or leaked resource. See docs/development/README.md.
// Usage: bun run test:vm            (inputs are environment variables)
import { chmod, isRegular, ls, mkdirp, mkdtemp, realpath, rmrf, stat, test } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { exec, killCurrent, output } from '../lib/run';
import { root } from '../lib/root';
import { fail as die } from '../lib/tools';

process.chdir(root);
if (Bun.argv.length > 2) die('Usage: bun run test:vm (see docs/development/README.md)', 2);

const toolchain = '1.99.1';
const env = Bun.env;
const caseTimeout = env.NESTLET_REAL_VM_CASE_TIMEOUT || '480';
const buildTimeout = env.NESTLET_REAL_VM_BUILD_TIMEOUT || '1200';
// Seams for scripts/test/vm.test.ts; the workflow never sets them.
const kvm = env.NESTLET_REAL_VM_KVM_DEVICE || '/dev/kvm';
const pinKernel =
  env.NESTLET_REAL_VM_PIN_KERNEL ||
  '08450c2a4dfd0fb752ad917b56d0c49b9a7f5b3ee92a614e5d3b824009cc4cba';
const pinDisk =
  env.NESTLET_REAL_VM_PIN_DISK ||
  'a868962514df6e6678042c72d4eebca7b842a2e4edd1df7e00bdf626a6fac15c';
const pinLegacy =
  env.NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS ||
  'b0baa3f5261caabe75cc73d9384ff946275b43cefeaa7094d53d73760c93290e';
// Same pin as control/build.sh: a changed agent source needs a deliberate update of both.
const pinAgent =
  env.NESTLET_REAL_VM_PIN_AGENT ||
  '13d8b22258be05187701eb2995025bec63cf9d6cef6f712e7ab89aefc68941cb';

let diag = env.NESTLET_REAL_VM_DIAGNOSTICS || (await mkdtemp());
await mkdirp(diag);
if (ls(diag).length) die(`Diagnostics directory is not empty: ${diag}`, 2);
diag = await realpath(diag);
const work = await mkdtemp();

async function cleanup(): Promise<number> {
  killCurrent();
  await exec(['pkill', '-KILL', '-f', '--', work], { stdout: 'ignore', stderr: 'ignore' });
  await exec(['chmod', '-R', 'u+rwX', '--', work], { stdout: 'ignore', stderr: 'ignore' }); // cache entries are read-only
  await rmrf(work);
  if (!(await test('-e', work))) return 0;
  console.error(`Cleanup failed: ${work} remains`);
  return 1;
}
for (const [signal, code, message] of [
  ['SIGINT', 130, 'Interrupted'],
  ['SIGTERM', 143, 'Terminated'],
] as const) {
  process.on(signal, async () => {
    await cleanup();
    console.error(message);
    process.exit(code);
  });
}

let status = 0;
let revisionForSummary = '';
const summary: string[] = [];
class Exit {
  constructor(readonly code: number) { }
}
const exit = (code: number): never => {
  throw new Exit(code);
};
try {
  await verify();
  status = await finish();
} catch (error) {
  if (!(error instanceof Exit)) throw error;
  status = error.code;
}
process.exit((await cleanup()) || status);

async function verify(): Promise<void> {
  // ---- prerequisites: every problem is reported, none is skipped ----
  const problems: string[] = [];
  const fail = (m: string) => void problems.push(m);
  const sha = (file: string) => sha256File(file);
  const pinned = async (file: string, expected: string, label: string) => {
    if ((await sha(file)) !== expected)
      fail(`${label} does not match its pinned SHA-256 ${expected}: ${file}`);
  };
  const fixture = async (variable: string, initramfsPin?: string) => {
    const dir = env[variable] || '';
    if (!dir) return fail(`${variable} is not set`);
    if (!dir.startsWith('/')) return fail(`${variable} must be an absolute path`);
    for (const f of ['bzImage', 'initramfs.cpio.gz', 'base.qcow2', 'SHA256SUMS']) {
      if (!(await isRegular(`${dir}/${f}`)))
        return fail(`${variable}: ${dir}/${f} is not a regular file`);
    }
    const sums = await exec(['sha256sum', '--strict', '-c', 'SHA256SUMS'], {
      cwd: dir,
      stdout: 'ignore',
      stderr: 'ignore',
    });
    if (sums.status) return fail(`${variable}: checksum manifest verification failed in ${dir}`);
    await pinned(`${dir}/bzImage`, pinKernel, `${variable} kernel`);
    await pinned(`${dir}/base.qcow2`, pinDisk, `${variable} base disk`);
    if (initramfsPin)
      await pinned(`${dir}/initramfs.cpio.gz`, initramfsPin, `${variable} initramfs`);
  };
  const program = async (variable: string, expected?: string) => {
    const file = env[variable] || '';
    if (!file) return fail(`${variable} is not set`);
    if (!(file.startsWith('/') && (await isRegular(file)) && (await test('-x', file)))) {
      return fail(`${variable} must be an absolute path to an executable regular file: ${file}`);
    }
    if (expected) await pinned(file, expected, variable);
  };

  const os = await output(['uname', '-s']);
  const arch = await output(['uname', '-m']);
  if (os !== 'Linux' || arch !== 'x86_64') fail(`Linux x86-64 is required (found ${os} ${arch})`);
  const device =
    (await stat(kvm))?.isCharacterDevice() && (await test('-r', kvm)) && (await test('-w', kvm));
  if (!device) fail(`${kvm} is not a readable and writable device`);
  for (const tool of [
    'rustup',
    'git',
    'qemu-system-x86_64',
    'qemu-img',
    'passt',
    'sha256sum',
    'unshare',
    'mount',
    'ip',
    'timeout',
    'pkill',
    'pgrep',
    'gcc',
    'tar',
    'jq',
    'mkfs.ext4',
    'debugfs',
    'chmod',
  ]) {
    if (!Bun.which(tool)) fail(`missing tool: ${tool}`);
  }
  const protoc = env.PROTOC || Bun.which('protoc') || '';
  if (!(
    protoc &&
    (await test('-x', protoc)) &&
    (await output([protoc, '--version'], {}, true)) === 'libprotoc 36.2'
  )) {
    fail('protoc 36.2 is required on PATH or in PROTOC');
  }
  if (
    Bun.which('rustup') &&
    !(await output(['rustup', 'run', toolchain, 'rustc', '--version'], {}, true)).startsWith(
      `rustc ${toolchain} `,
    )
  ) {
    fail(`Rust ${toolchain} is not installed`);
  }
  if (Bun.which('unshare')) {
    const ns = await exec(['unshare', '--user', '--map-root-user', '--net', '--mount', 'true'], {
      stdout: 'ignore',
      stderr: 'ignore',
    });
    if (ns.status) fail('unprivileged user, network and mount namespaces are unavailable');
  }
  await fixture('NESTLET_QEMU_SMOKE_FIXTURE');
  await fixture('NESTLET_CONTROL_SMOKE_FIXTURE');
  const firmware = `${env.NESTLET_CONTROL_SMOKE_FIXTURE}/qboot.rom`;
  if (!(await isRegular(firmware)))
    fail(`NESTLET_CONTROL_SMOKE_FIXTURE: ${firmware} is not a regular file`);
  await fixture('NESTLET_NETWORK_FIXTURE');
  await fixture('NESTLET_LEGACY_CONTROL_FIXTURE', pinLegacy);
  await program('NESTLET_NETWORK_HELPER');
  await program('NESTLET_OCI_HELPER');
  await program('NESTLET_FOREGROUND_AGENT', pinAgent);
  await program('NESTLET_CLI_SMOKE_SHELL');
  const shell = env.NESTLET_CLI_SMOKE_SHELL || '';
  if (shell && (await test('-x', shell))) {
    const applets = (
      await exec([shell, '--list'], { stdout: 'pipe', stderr: 'ignore' })
    ).stdout.split('\n');
    for (const applet of ['sh', 'nslookup', 'wget']) {
      if (!applets.includes(applet))
        fail(`NESTLET_CLI_SMOKE_SHELL lacks the BusyBox applet ${applet}`);
    }
  }
  let revision = await output(['git', 'rev-parse', 'HEAD'], { stderr: 'ignore' });
  if (!revision) fail('cannot determine the tested git revision');
  if (problems.length) {
    const text = problems.map((p) => `Missing or invalid prerequisite: ${p}\n`).join('');
    await Bun.write(`${diag}/prerequisites.txt`, text);
    console.error(text.replace(/\n$/, ''));
    console.error('Real-VM verification did NOT run; no real-VM coverage was obtained.');
    exit(1);
  }
  if (await output(['git', 'status', '--porcelain'], { stderr: 'ignore' })) revision += '-dirty';

  const firstLine = async (cmd: string[]) => (await output(cmd)).split('\n')[0];
  const lines = [
    `revision: ${revision}`,
    `date: ${new Date().toISOString().replace(/\.\d{3}Z$/, 'Z')}`,
    `host: ${os} ${await output(['uname', '-r'])} ${arch}`,
    `qemu: ${await firstLine(['qemu-system-x86_64', '--version'])}`,
    `qemu-img: ${await firstLine(['qemu-img', '--version'])}`,
  ];
  for (const v of [
    'NESTLET_QEMU_SMOKE_FIXTURE',
    'NESTLET_CONTROL_SMOKE_FIXTURE',
    'NESTLET_NETWORK_FIXTURE',
    'NESTLET_LEGACY_CONTROL_FIXTURE',
  ]) {
    lines.push(`${v}=${env[v]} SHA256SUMS=${await sha(`${env[v]}/SHA256SUMS`)}`);
  }
  for (const v of [
    'NESTLET_NETWORK_HELPER',
    'NESTLET_OCI_HELPER',
    'NESTLET_FOREGROUND_AGENT',
    'NESTLET_CLI_SMOKE_SHELL',
  ]) {
    lines.push(`${v}=${env[v]} sha256=${await sha(env[v]!)}`);
  }
  await Bun.write(`${diag}/environment.txt`, lines.join('\n') + '\n');
  console.log(lines.join('\n'));

  // ---- build once, outside the private TMPDIR, so cases only run tests ----
  console.log('==> build test binaries');
  const built = await logged(`${diag}/build.log`, [
    'timeout',
    '--kill-after=30',
    buildTimeout,
    'rustup',
    'run',
    toolchain,
    'cargo',
    'test',
    '-p',
    'nestlet-runtime',
    '--test',
    'conformance',
    '--test',
    'host_grpc',
    '--no-run',
    '--locked',
    '--offline',
  ]);
  if (built) {
    console.error(
      (await Bun.file(`${diag}/build.log`).text())
        .replace(/\n$/, '')
        .split('\n')
        .slice(-40)
        .join('\n'),
    );
    console.error(`Build failed or timed out (see ${diag}/build.log)`);
    exit(1);
  }

  // Every instance directory is created under TMPDIR; anything left there after a case is a leak.
  env.TMPDIR = work;
  revisionForSummary = revision;
  const conformance = (name: string) => [
    'rustup',
    'run',
    toolchain,
    'cargo',
    'test',
    '-p',
    'nestlet-runtime',
    '--test',
    'conformance',
    name,
    '--locked',
    '--offline',
    '--',
    '--ignored',
    '--exact',
    '--nocapture',
  ];
  const hostGrpc = (name: string) => [
    'rustup',
    'run',
    toolchain,
    'cargo',
    'test',
    '-p',
    'nestlet-runtime',
    '--test',
    'host_grpc',
    name,
    '--locked',
    '--offline',
    '--',
    '--ignored',
    '--exact',
    '--nocapture',
  ];

  await runCase(
    'readiness',
    ['guest_ready_and_owned_cleanup'],
    conformance('guest_ready_and_owned_cleanup'),
    { NESTLET_TEST_BACKEND: 'qemu', NESTLET_QEMU_SMOKE_FIXTURE: env.NESTLET_QEMU_SMOKE_FIXTURE },
  );
  await runCase('legacy-control', [], conformance('legacy_guest_control_rejected'), {
    NESTLET_TEST_BACKEND: 'qemu',
    NESTLET_CONTROL_SMOKE_FIXTURE: env.NESTLET_LEGACY_CONTROL_FIXTURE,
  });
  await runCase(
    'guest-conformance',
    'guest_control guest_process_execution workspace_exec workspace_disk workspace_network_offline workspace_default_dns local_dns_http_https_and_proxy default_dns_forwarder forwarding_collision_and_isolation guest_oci_preparation consumer_api'.split(
      ' ',
    ),
    [
      'bash',
      'crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh',
      'guest_conformance',
    ],
    {
      NESTLET_CLI_SMOKE_SHELL: undefined,
      NESTLET_TEST_BACKEND: 'qemu',
      NESTLET_CONTROL_SMOKE_FIXTURE: env.NESTLET_NETWORK_FIXTURE,
      NESTLET_NETWORK_HELPER: env.NESTLET_NETWORK_HELPER,
      NESTLET_OCI_HELPER: env.NESTLET_OCI_HELPER,
    },
  );
  for (const test of [
    'real_qemu::cli::real_qemu_native_cli',
    'real_qemu::cli::real_qemu_guest_statistics',
  ]) {
    await runCase(test.split('::real_qemu_').pop()!, [], hostGrpc(test), {
      NESTLET_CONTROL_SMOKE_FIXTURE: env.NESTLET_CONTROL_SMOKE_FIXTURE,
      NESTLET_OCI_HELPER: env.NESTLET_OCI_HELPER,
      NESTLET_FOREGROUND_AGENT: env.NESTLET_FOREGROUND_AGENT,
      NESTLET_CLI_SMOKE_SHELL: env.NESTLET_CLI_SMOKE_SHELL,
    });
  }
}

// Runs a command with stdout and stderr in one file; returns its status.
async function logged(
  log: string,
  cmd: string[],
  extra?: Record<string, string | undefined>,
): Promise<number> {
  // bash only to send stdout and stderr to the same file, as `>log 2>&1` does.
  return (
    await exec(['bash', '-c', 'exec "$@" >"$LOG_FILE" 2>&1', 'bash', ...cmd], {
      env: { ...extra, LOG_FILE: log },
    })
  ).status;
}

async function runCase(
  name: string,
  rows: string[],
  cmd: string[],
  extra: Record<string, string | undefined>,
): Promise<void> {
  const start = Date.now();
  const log = `${diag}/${name}.log`;
  console.log(`==> ${name}`);
  const code = await logged(log, ['timeout', '--kill-after=30', caseTimeout, ...cmd], extra);
  const text = await Bun.file(log).text();
  const logLines = text.split('\n');
  const reasons: string[] = [];
  if (code === 124 || code === 137) reasons.push(`timed out after ${caseTimeout}s`);
  else if (code) reasons.push(`exit status ${code}`);
  else if (
    !logLines.includes('running 1 test') ||
    !logLines.some((l) => /^test result: ok\. 1 passed; 0 failed; 0 ignored;/.test(l))
  ) {
    reasons.push('the requested test did not run exactly once and pass');
  }
  // The macOS guest cases cannot run on a Linux host; every other skip or failure is an error.
  if (
    logLines.some(
      (l) =>
        !/^macos_[a-z_]+ \| [A-Za-z]+ \| .* \| skipped: missing MacOsGuest$/.test(l) &&
        /\| (skipped|failed)/.test(l),
    )
  ) {
    reasons.push('a case was skipped or failed');
  }
  for (const row of rows) {
    if (!logLines.some((l) => new RegExp(`^${row} \\| [A-Za-z]+ \\| .* \\| passed$`).test(l)))
      reasons.push(`case ${row} did not report passed`);
  }
  const leaked = ls(work);
  const procs = await exec(['pgrep', '-af', '--', work], { stdout: 'pipe' });
  if (leaked.length || procs.status === 0) {
    reasons.push(`resources leaked: ${leaked.join(' ')}`);
    await Bun.write(`${diag}/${name}.leaked`, leaked.map((l) => `${l}\n`).join('') + procs.stdout);
    await exec(['pkill', '-KILL', '-f', '--', work], { stdout: 'ignore', stderr: 'ignore' });
    await exec(['chmod', '-R', 'u+rwX', '--', work], { stdout: 'ignore', stderr: 'ignore' }); // cache entries are read-only
    for (const entry of ls(work)) await rmrf(`${work}/${entry}`);
  }
  const seconds = Math.floor((Date.now() - start) / 1000);
  if (reasons.length) {
    console.log(
      logLines
        .slice(0, text.endsWith('\n') ? -1 : undefined)
        .slice(-60)
        .map((l) => `    | ${l}`)
        .join('\n'),
    );
    summary.push(`FAIL ${name} (${seconds}s): ${reasons.join('; ')}`);
    status = 1;
  } else {
    summary.push(`PASS ${name} (${seconds}s)`);
  }
}

async function finish(): Promise<number> {
  const text = [`revision: ${revisionForSummary}`, ...summary].join('\n') + '\n';
  await Bun.write(`${diag}/summary.txt`, text);
  console.log(text.replace(/\n$/, ''));
  if (status) console.error(`Real-VM verification FAILED; diagnostics: ${diag}`);
  else console.log(`Real-VM verification passed for ${revisionForSummary}; diagnostics: ${diag}`);
  return status;
}
