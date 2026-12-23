// Regression checks of check/index.ts and test/rig.ts with simulated tools on PATH.
// They need no real toolchain and are NOT verification of the repository.
import { afterAll, beforeAll, beforeEach, expect, setDefaultTimeout, test } from 'bun:test';
import { $ } from 'bun';
import { chmod, mkdirp, mkdtemp, rmrf } from '../lib/fs';
import { root } from '../lib/root';

setDefaultTimeout(60_000);
const tmp = await mkdtemp();
const bin = `${tmp}/bin`;
const log = `${tmp}/log`;
const rigArgs = `${tmp}/rig-args`;
afterAll(() => rmrf(tmp));

const stub = async (name: string, body: string) => {
  await Bun.write(`${bin}/${name}`, `#!/usr/bin/env bash\n${body}\n`);
  await chmod('755', `${bin}/${name}`);
};
beforeAll(async () => {
  await mkdirp(bin);
  for (const tool of ['bash', 'env']) await $`ln -s ${Bun.which(tool)} ${bin}/${tool}`;
  await stub(
    'rustup',
    String.raw`printf '%s\n' "$*" >>"$LOG"
if [[ $* == 'run 1.99.1 rustc --version' ]]; then echo 'rustc 1.99.1 (fixture)'; exit; fi
if [[ $FAIL_CHECK == yes && $* == *'cargo check '* ]]; then exit 7; fi
if [[ $* == *'cargo run '* ]]; then
  case $ARCH_CASE in
    violation) echo '{"format_version":1,"outcome":"violation","findings":[{"rule":"ARCH-DENIED-EDGE","severity":"error"}]}'; exit 1 ;;
    error) echo '{"format_version":1,"outcome":"analysis_error","findings":[{"rule":"ARCH-ANALYSIS-ERROR","severity":"error"}]}'; exit 2 ;;
    invalid) echo 'not-json'; exit 0 ;;
  esac
  if [[ $PENDING == yes ]]; then
    echo '{"format_version":1,"outcome":"success","findings":[{"rule":"ARCH-EXCEPTION-PENDING-REVIEW","severity":"warning"}]}'
  else
    echo '{"format_version":1,"outcome":"success","findings":[]}'
  fi
fi`,
  );
  await stub(
    'cargo-deny',
    String.raw`printf 'cargo-deny %s\n' "$*" >>"$LOG"
if [[ $1 == --version ]]; then echo 'cargo-deny 0.22.3'; fi`,
  );
  await stub(
    'openspec',
    String.raw`printf 'openspec %s\n' "$*" >>"$LOG"
if [[ $1 == --version ]]; then echo 2.3.0; fi`,
  );
  await stub(
    'npm',
    String.raw`printf 'npm %s\n' "$*" >>"$LOG"
if [[ $FAIL_TYPESCRIPT == yes ]]; then exit 8; fi`,
  );
  await stub(
    'make',
    String.raw`printf 'make %s\n' "$*" >>"$LOG"
if [[ $FAIL_GO == yes && $* == *sdks/go* ]]; then exit 9; fi
if [[ $FAIL_PYTHON == yes && $* == *sdks/python* ]]; then exit 10; fi`,
  );
  await stub('go', String.raw`printf 'go %s\n' "$*" >>"$LOG"`);
  await stub('bun', String.raw`printf 'bun %s\n' "$*" >>"$LOG"`);
  await stub('uv', 'exit 0');
  await stub(
    'cargo',
    String.raw`printf '<%s>\n' "$@" >"$RIG_ARGS"
exit $((RIG_STATUS))`,
  );
  await $`ln -s cargo ${bin}/buf`;
});
beforeEach(async () => {
  await Bun.write(log, '');
  await rmrf(rigArgs);
});

async function run(script: string, args: string[], env: Record<string, string> = {}) {
  const p = Bun.spawn([process.execPath, `${root}/scripts/${script}`, ...args], {
    env: { PATH: bin, LOG: log, RIG_ARGS: rigArgs, ...env },
    stdout: 'pipe',
    stderr: 'pipe',
  });
  const [out, err, status] = await Promise.all([
    new Response(p.stdout).text(),
    new Response(p.stderr).text(),
    p.exited,
  ]);
  return { status, output: out + err };
}
const check = (env?: Record<string, string>, ...args: string[]) => run('check/index.ts', args, env);
const logged = () => Bun.file(log).text();

for (const status of [0, 1, 2]) {
  test(`test:rig forwards its arguments unchanged and returns status ${status}`, async () => {
    const r = await run('test/rig.ts', ['--only', 'two words', '--node', 'vm'], {
      RIG_STATUS: String(status),
    });
    expect(r.status).toBe(status);
    const expected = [
      'run',
      '--release',
      '--locked',
      '-p',
      'nestlet-rig',
      '--',
      'run',
      '--only',
      'two words',
      '--node',
      'vm',
    ];
    expect(await Bun.file(rigArgs).text()).toBe(expected.map((a) => `<${a}>\n`).join(''));
  });
}

test('local checks pass and never start the rig', async () => {
  const r = await check();
  expect(r.status).toBe(0);
  expect(r.output).toContain('Local checks completed');
  expect(await Bun.file(rigArgs).exists()).toBe(false);
  const calls = await logged();
  for (const line of [
    'openspec validate --all --strict --no-interactive',
    'cargo run --locked -p workspace-inventory',
    'npm --prefix sdks/typescript run verify',
    'make -C sdks/go verify',
    'make -C sdks/python verify',
    'go -C helpers/net test ./...',
    'bun scripts/net/build.ts',
  ]) {
    expect(calls).toContain(line);
  }
});
test('the integration gate is blocked', async () => {
  const r = await check({}, '--integration');
  expect(r.status).toBe(1);
  expect(r.output).toContain(
    'Integration blocked: no review platform or verifiable human approval',
  );
});
test('an unknown argument is a usage error', async () =>
  expect((await check({}, 'local')).status).toBe(2));
test('a failed TypeScript gate fails the run with its status', async () => {
  const r = await check({ FAIL_TYPESCRIPT: 'yes' });
  expect(r.status).toBe(8);
  expect(r.output).toContain(
    'Verification incomplete or failed at: TypeScript client checks (exit 8)',
  );
});
test('a failed Go gate fails the run with its status', async () => {
  const r = await check({ FAIL_GO: 'yes' });
  expect(r.status).toBe(9);
  expect(r.output).toContain('Go client checks');
});
test('a failed Python gate fails the run with its status', async () => {
  const r = await check({ FAIL_PYTHON: 'yes' });
  expect(r.status).toBe(10);
  expect(r.output).toContain('Python client checks');
});
test('a failed Rust check stops the run', async () => {
  const r = await check({ FAIL_CHECK: 'yes' });
  expect(r.status).toBe(7);
  expect(r.output).toContain('Rust compilation');
});
test('architecture violation, error and invalid result', async () => {
  const violation = await check({ ARCH_CASE: 'violation' });
  expect(violation.status).toBe(1);
  expect(violation.output).toContain('ARCH-DENIED-EDGE');
  const error = await check({ ARCH_CASE: 'error' });
  expect(error.status).toBe(2);
  expect(error.output).toContain('ARCH-ANALYSIS-ERROR');
  const invalid = await check({ ARCH_CASE: 'invalid' });
  expect(invalid.status).not.toBe(0);
  expect(invalid.output).toContain('Invalid or unsuccessful architecture result');
});
test('missing prerequisites are named', async () => {
  for (const tool of ['cargo-deny', 'buf']) {
    await $`mv ${bin}/${tool} ${tmp}/${tool}`;
    try {
      const r = await check();
      expect(r.status).not.toBe(0);
      expect(r.output).toContain(`Missing prerequisite: ${tool}`);
    } finally {
      await $`mv ${tmp}/${tool} ${bin}/${tool}`;
    }
  }
});
test('a pending architecture exception asks for human review and blocks integration', async () => {
  expect((await check({ PENDING: 'yes' })).output).toContain('human review');
  const integration = await check({ PENDING: 'yes' }, '--integration');
  expect(integration.status).not.toBe(0);
  expect(integration.output).toContain('approval is not verified');
  const approved = await check({ PENDING: 'yes', APPROVED: 'yes' }, '--integration');
  expect(approved.status).not.toBe(0);
});
test('the Bun pin in package.json is the Bun running the checks', async () => {
  const pkg = await Bun.file(`${root}/scripts/package.json`).json();
  expect(pkg.packageManager).toBe(`bun@${Bun.version}`);
  expect(pkg.engines.bun).toBe(Bun.version);
});
