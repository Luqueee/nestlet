// Deterministic checks of test/vm.ts with simulated tools, fixtures and a fake KVM device.
// They need no KVM and are NOT real-VM coverage.
import { $ } from 'bun';
import { afterAll, beforeAll, beforeEach, expect, setDefaultTimeout, test } from 'bun:test';
import { chmod, ls, mkdirp, mkdtemp, rmrf } from '../lib/fs';
import { root } from '../lib/root';

setDefaultTimeout(120_000);
const tmp = await mkdtemp();
const project = `${tmp}/project`;
const bin = `${tmp}/bin`;
const fx = `${tmp}/fx`;
const log = `${tmp}/log`;
const tmpdirForRuns = `${tmp}/tmpdir`;
const diag = `${tmp}/diag`;
afterAll(async () => {
  await $`pkill -KILL -f -- ${tmp}`.nothrow().quiet();
  await rmrf(tmp);
});

const stub = async (name: string, body: string) => {
  await Bun.write(`${bin}/${name}`, `#!/usr/bin/env bash\n${body}\n`);
  await chmod('755', `${bin}/${name}`);
};
const sha = async (file: string) =>
  new Bun.CryptoHasher('sha256').update(await Bun.file(file).arrayBuffer()).digest('hex');
const fixture = async (dir: string, initramfs: string) => {
  await Bun.write(`${dir}/bzImage`, 'kernel');
  await Bun.write(`${dir}/base.qcow2`, 'disk');
  await Bun.write(`${dir}/initramfs.cpio.gz`, initramfs);
  await Bun.write(`${dir}/qboot.rom`, 'firmware');
  await $`sha256sum bzImage initramfs.cpio.gz base.qcow2 > SHA256SUMS`.cwd(dir);
};
const busybox = async (applets: string) => {
  await Bun.write(`${fx}/busybox`, `#!/usr/bin/env bash\nprintf "${applets}"\n`);
  await chmod('755', `${fx}/busybox`);
};

let baseEnv: Record<string, string>;
beforeAll(async () => {
  for (const d of [
    bin,
    fx,
    `${project}/scripts`,
    `${project}/crates/nestlet-runtime/tests/fixtures/control`,
  ])
    await mkdirp(d);
  await $`cp -r ${root}/scripts/lib ${project}/scripts/lib`.quiet();
  await mkdirp(`${project}/scripts/test`);
  await $`cp ${root}/scripts/test/vm.ts ${project}/scripts/test/vm.ts`.quiet();
  for (const tool of [
    'bash',
    'env',
    'cat',
    'ls',
    'mkdir',
    'mktemp',
    'cut',
    'grep',
    'sed',
    'tee',
    'find',
    'rm',
    'tail',
    'sort',
    'date',
    'head',
    'timeout',
    'pgrep',
    'pkill',
    'sha256sum',
    'sleep',
    'wc',
    'tr',
    'mkfifo',
    'chmod',
    'test',
    'realpath',
    'id',
  ])
    await $`ln -s ${Bun.which(tool)} ${bin}/${tool}`;
  for (const tool of ['unshare', 'mount', 'ip', 'gcc', 'tar', 'jq', 'mkfs.ext4', 'debugfs', 'passt'])
    await stub(tool, 'echo "$0 stub"');
  await stub('qemu-system-x86_64', 'echo "QEMU emulator version 0.0 (stub)"');
  await stub('qemu-img', 'echo "qemu-img version 0.0 (stub)"');
  await stub('protoc', 'echo "libprotoc 36.2"');
  await stub(
    'uname',
    String.raw`[[ $FAKE_OS ]] && { echo "$FAKE_OS"; exit; }
case $1 in -m) echo x86_64 ;; -r) echo 1.0 ;; *) echo Linux ;; esac`,
  );
  await stub('git', 'case $1 in rev-parse) echo 0123456789abcdef0123456789abcdef01234567 ;; esac');
  // String.raw keeps the shell's backslashes; `\${` stands for a literal `${` (an interpolation otherwise).
  await stub(
    'rustup',
    String.raw`printf '%s | %s\n' "$*" "$(env | grep '^NESTLET_[A-Z_]*FIXTURE=\|^NESTLET_OCI\|^NESTLET_CLI\|^NESTLET_FORE' | sort | tr '\n' ' ')" >>"$LOG"
case $* in
  'run 1.99.1 rustc --version') echo 'rustc 1.99.1 (stub)'; exit ;;
  *--no-run*) [[ $FAIL_BUILD ]] && { echo 'error: build failed'; exit 101; }; exit 0 ;;
esac
args=("$@"); name=
for i in "\${!args[@]}"; do [[ \${args[i]} == --test ]] && name=\${args[i+2]}; done
mode=; [[ $INJECT == "$name":* ]] && mode=\${INJECT##*:}
case $name in
  guest_conformance) rows='guest_control guest_process_execution workspace_exec workspace_disk workspace_network_offline workspace_default_dns local_dns_http_https_and_proxy default_dns_forwarder forwarding_collision_and_isolation guest_oci_preparation consumer_api' ;;
  guest_ready_and_owned_cleanup) rows=$name ;;
  *) rows= ;;
esac
[[ $mode == zero ]] && { echo 'running 0 tests'; echo 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out'; exit 0; }
echo 'running 1 test'
printf 'test %s ... ' "$name"
if [[ $rows ]]; then
  echo 'case | tier | backend | result'
  for r in $rows; do
    [[ $mode == skip && $r == workspace_exec ]] && echo "$r | Guest | qemu | skipped: missing GuestControl" || echo "$r | Guest | qemu | passed"
  done
fi
[[ $mode == fail ]] && { echo FAILED; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored;'; exit 101; }
[[ $mode == hang ]] && sleep 30
[[ $mode == leak ]] && mkdir "$TMPDIR/nestlet-1-1"
[[ $mode == leakproc ]] && { mkfifo "$LOG.fifo"; bash -c 'read -t 30 <>"$1"' "$TMPDIR/vm" "$LOG.fifo" >/dev/null 2>&1 & }
echo ok
echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out'`.replaceAll(
      '\\$',
      '$',
    ),
  );
  await Bun.write(
    `${project}/crates/nestlet-runtime/tests/fixtures/control/test-default-dns.sh`,
    '#!/usr/bin/env bash\nrustup run 1.99.1 cargo test -p nestlet-runtime --test conformance "$1" --locked --offline -- --ignored --exact --nocapture\n',
  );
  for (const name of ['readiness', 'control', 'network', 'legacy'])
    await fixture(`${fx}/${name}`, name);
  for (const name of ['helper', 'oci', 'agent']) {
    await Bun.write(`${fx}/${name}`, name);
    await chmod('755', `${fx}/${name}`);
  }
  await busybox('sh\\nnslookup\\nwget\\n');
  baseEnv = {
    PATH: bin,
    LOG: log,
    TMPDIR: tmpdirForRuns,
    NESTLET_QEMU_SMOKE_FIXTURE: `${fx}/readiness`,
    NESTLET_CONTROL_SMOKE_FIXTURE: `${fx}/control`,
    NESTLET_NETWORK_FIXTURE: `${fx}/network`,
    NESTLET_LEGACY_CONTROL_FIXTURE: `${fx}/legacy`,
    NESTLET_NETWORK_HELPER: `${fx}/helper`,
    NESTLET_OCI_HELPER: `${fx}/oci`,
    NESTLET_FOREGROUND_AGENT: `${fx}/agent`,
    NESTLET_CLI_SMOKE_SHELL: `${fx}/busybox`,
    NESTLET_REAL_VM_KVM_DEVICE: '/dev/null',
    NESTLET_REAL_VM_PIN_KERNEL: await sha(`${fx}/readiness/bzImage`),
    NESTLET_REAL_VM_PIN_DISK: await sha(`${fx}/readiness/base.qcow2`),
    NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS: await sha(`${fx}/legacy/initramfs.cpio.gz`),
    NESTLET_REAL_VM_PIN_AGENT: await sha(`${fx}/agent`),
    NESTLET_REAL_VM_CASE_TIMEOUT: '60',
  };
});
beforeEach(async () => {
  await rmrf(diag);
  await rmrf(tmpdirForRuns);
  await mkdirp(tmpdirForRuns);
  await Bun.write(log, '');
});

let out = '';
async function run(extra: Record<string, string> = {}, args: string[] = []): Promise<number> {
  const p = Bun.spawn([process.execPath, `${project}/scripts/test/vm.ts`, ...args], {
    env: { ...baseEnv, NESTLET_REAL_VM_DIAGNOSTICS: diag, ...extra },
    stdout: 'pipe',
    stderr: 'pipe',
  });
  const [o, e, status] = await Promise.all([
    new Response(p.stdout).text(),
    new Response(p.stderr).text(),
    p.exited,
  ]);
  out = o + e;
  return status;
}
async function fails(
  message: string,
  extra: Record<string, string> = {},
  { cargoTests = false } = {},
) {
  const status = await run(extra);
  expect(status, `expected failure: ${message}\n${out}`).not.toBe(0);
  expect(out, `missing message: ${message}`).toContain(message);
  if (!cargoTests) expect(await Bun.file(log).text()).not.toContain('--exact');
}
const withMoved = async (from: string, to: string, body: () => Promise<void>) => {
  await $`mv ${from} ${to}`;
  try {
    await body();
  } finally {
    await $`mv ${to} ${from}`;
  }
};

test('success: every command and its fixture inputs, nothing leaked', async () => {
  expect(await run(), out).toBe(0);
  const summary = await Bun.file(`${diag}/summary.txt`).text();
  expect(summary.match(/^PASS/gm)).toHaveLength(5);
  expect(summary).not.toContain('FAIL');
  expect(summary).toContain('revision: 0123456789abcdef');
  expect(ls(tmpdirForRuns)).toEqual([]);
  const calls = (await Bun.file(log).text()).split('\n');
  for (const t of [
    'guest_ready_and_owned_cleanup',
    'legacy_guest_control_rejected',
    'guest_conformance',
    'real_qemu::cli::real_qemu_native_cli',
    'real_qemu::cli::real_qemu_guest_statistics',
  ]) {
    expect(
      calls.filter(
        (l) => l.includes(` ${t} --locked --offline`) && l.includes('--exact --nocapture'),
      ),
      `${t} not run once`,
    ).toHaveLength(1);
  }
  const text = calls.join('\n');
  expect(text).toMatch(
    new RegExp(
      `conformance legacy_guest_control_rejected.*NESTLET_CONTROL_SMOKE_FIXTURE=${fx}/legacy`,
    ),
  );
  expect(text).toMatch(
    new RegExp(`conformance guest_conformance.*NESTLET_CONTROL_SMOKE_FIXTURE=${fx}/network`),
  );
  expect(text).toMatch(
    new RegExp(
      `host_grpc real_qemu::cli::real_qemu_native_cli.*NESTLET_CONTROL_SMOKE_FIXTURE=${fx}/control`,
    ),
  );
  expect(await Bun.file(`${diag}/environment.txt`).text()).not.toBe('');
  expect(await Bun.file(`${diag}/guest-conformance.log`).text()).not.toBe('');
});

test('arguments are refused', async () => expect(await run({}, ['x'])).toBe(2));
test('unset helper', () =>
  fails('NESTLET_NETWORK_HELPER is not set', { NESTLET_NETWORK_HELPER: '' }));
test('unset legacy fixture', () =>
  fails(
    'NESTLET_LEGACY_CONTROL_FIXTURE is not set',
    { NESTLET_LEGACY_CONTROL_FIXTURE: '' },
    { cargoTests: true },
  ));
test('relative fixture', () =>
  fails(
    'must be an absolute path',
    { NESTLET_CONTROL_SMOKE_FIXTURE: 'relative' },
    { cargoTests: true },
  ));
test('missing KVM device', () =>
  fails('is not a readable and writable device', {
    NESTLET_REAL_VM_KVM_DEVICE: `${tmp}/missing-kvm`,
  }));
test('not Linux x86-64', () =>
  fails('Linux x86-64 is required', { FAKE_OS: 'Darwin' }, { cargoTests: true }));
test('legacy initramfs pin', () =>
  fails(
    'does not match its pinned SHA-256',
    { NESTLET_REAL_VM_PIN_LEGACY_INITRAMFS: '0' },
    { cargoTests: true },
  ));
test('agent pin', () =>
  fails(
    'NESTLET_FOREGROUND_AGENT does not match its pinned',
    { NESTLET_REAL_VM_PIN_AGENT: '0' },
    { cargoTests: true },
  ));
test('missing guest firmware', () =>
  withMoved(`${fx}/control/qboot.rom`, `${tmp}/qboot.bak`, () =>
    fails('qboot.rom is not a regular file'),
  ));
test('missing qemu-img', () =>
  withMoved(`${bin}/qemu-img`, `${tmp}/qemu-img.bak`, () => fails('missing tool: qemu-img')));
test('tampered fixture disk', async () => {
  const disk = `${fx}/network/base.qcow2`;
  await withMoved(disk, `${fx}/network/base.bak`, async () => {
    await Bun.write(disk, 'x');
    await fails('NESTLET_NETWORK_FIXTURE: checksum manifest verification failed');
    await rmrf(disk);
  });
});
test('BusyBox without nslookup', async () => {
  await busybox('sh\\n');
  try {
    await fails('lacks the BusyBox applet nslookup', {}, { cargoTests: true });
  } finally {
    await busybox('sh\\nnslookup\\nwget\\n');
  }
});
test('occupied diagnostics directory', async () => {
  const occupied = `${tmp}/occupied`;
  await Bun.write(`${occupied}/file`, '');
  expect(await run({ NESTLET_REAL_VM_DIAGNOSTICS: occupied })).toBe(2);
});
test('build failure', () => fails('Build failed or timed out', { FAIL_BUILD: '1' }));
test('a failing case does not stop later cases', async () => {
  await fails('FAIL guest-conformance', { INJECT: 'guest_conformance:fail' }, { cargoTests: true });
  expect(out).toContain('PASS native_cli');
  expect(out).toContain('exit status 101');
});
test('a test that did not run exactly once', () =>
  fails(
    'the requested test did not run exactly once and pass',
    { INJECT: 'real_qemu::cli::real_qemu_guest_statistics:zero' },
    { cargoTests: true },
  ));
test('a skipped case', () =>
  fails(
    'a case was skipped or failed',
    { INJECT: 'guest_conformance:skip' },
    { cargoTests: true },
  ));
test('a timeout', () =>
  fails(
    'timed out after 1s',
    { INJECT: 'legacy_guest_control_rejected:hang', NESTLET_REAL_VM_CASE_TIMEOUT: '1' },
    { cargoTests: true },
  ));
test('a leaked directory', async () => {
  await fails(
    'resources leaked: nestlet-1-1',
    { INJECT: 'real_qemu::cli::real_qemu_native_cli:leak' },
    { cargoTests: true },
  );
  expect(await Bun.file(`${diag}/native_cli.leaked`).exists()).toBe(true);
  expect(ls(tmpdirForRuns)).toEqual([]);
});
test('a leaked process', async () => {
  await fails(
    'resources leaked',
    { INJECT: 'real_qemu::cli::real_qemu_guest_statistics:leakproc' },
    { cargoTests: true },
  );
  expect((await $`pgrep -f -- ${tmpdirForRuns}`.nothrow().quiet()).exitCode).toBe(1);
});
