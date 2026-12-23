// Local verification: `bun run check` (add `--integration` for the integration gate).
import { root } from '../lib/root';
import { exec, Steps } from '../lib/run';
import { fail, pins, requireTools, requireVersion } from '../lib/tools';

process.chdir(root);
const args = Bun.argv.slice(2);
if (args.length > 1 || (args.length === 1 && args[0] !== '--integration')) {
  fail('Usage: bun run check [--integration]', 2);
}
const integration = args[0] === '--integration';

const steps = new Steps(
  (step, status) => `Verification incomplete or failed at: ${step} (exit ${status})`,
  (step) => `Verification interrupted at: ${step}`,
);
requireTools(['rustup', 'cargo-deny', 'openspec', 'npm', 'go', 'buf', 'uv']);
steps.step = 'tool versions';
const { rust, cargoDeny, openspec, bun } = pins;
await requireVersion(
  ['rustup', 'run', rust, 'rustc', '--version'],
  `rustc ${rust} `,
  `Rust ${rust} required`,
  true,
);
await requireVersion(
  ['cargo-deny', '--version'],
  `cargo-deny ${cargoDeny}`,
  `cargo-deny ${cargoDeny} required`,
);
await requireVersion(['openspec', '--version'], openspec, `OpenSpec ${openspec} required`);
if (Bun.version !== bun) fail(`Bun ${bun} required`);
console.log(`Tools: Rust ${rust}; cargo-deny ${cargoDeny}; OpenSpec ${openspec}; Bun ${bun}`);

const rustup = ['rustup', 'run', rust];
const host = { NESTLET_HOST_BIN: `${root}/target/debug/nestletd` };
await steps.run('Rust formatting', [...rustup, 'cargo', 'fmt', '--all', '--', '--check']);
await steps.run('Rust compilation', [
  ...rustup,
  'cargo',
  'check',
  '--workspace',
  '--all-targets',
  '--locked',
]);
await steps.run('Rust Clippy', [
  ...rustup,
  'cargo',
  'clippy',
  '--workspace',
  '--all-targets',
  '--locked',
  '--',
  '-D',
  'warnings',
]);
await steps.run('Rust and architecture tests', [
  ...rustup,
  'cargo',
  'test',
  '--workspace',
  '--locked',
]);
await steps.run('dependency bans', ['cargo-deny', 'deny', '--locked', 'check', 'bans'], {
  env: { RUSTUP_TOOLCHAIN: rust },
});
await steps.run('nestletd build', [
  ...rustup,
  'cargo',
  'build',
  '--workspace',
  '--bins',
  '--locked',
]);
await steps.run(
  'TypeScript client checks',
  ['npm', '--prefix', 'sdks/typescript', 'run', 'verify'],
  {
    env: host,
  },
);
await steps.run('Go client checks', ['make', '-C', 'sdks/go', 'verify'], { env: host });
await steps.run('Python client checks', ['make', '-C', 'sdks/python', 'verify'], { env: host });
await steps.run('network helper vet', ['go', '-C', 'helpers/net', 'vet', './...']);
await steps.run('network helper tests', ['go', '-C', 'helpers/net', 'test', './...']);
await steps.run('network helper builds', ['bun', 'scripts/net/build.ts']);
await steps.run('OpenSpec validation', [
  'openspec',
  'validate',
  '--all',
  '--strict',
  '--no-interactive',
]);

steps.begin('architecture policy');
const inventory = await exec(
  [
    ...rustup,
    'cargo',
    'run',
    '--locked',
    '-p',
    'workspace-inventory',
    '--',
    '--json',
    'Cargo.toml',
    'architecture-policy.json',
  ],
  { stdout: 'pipe' },
);
const result = inventory.stdout.replace(/\n+$/, '');
console.log(result);
if (inventory.status) steps.die(inventory.status);

steps.step = 'architecture result and pending review';
let findings: { rule: string }[] = [];
try {
  const r = JSON.parse(result);
  const valid =
    r.format_version === 1 &&
    r.outcome === 'success' &&
    Array.isArray(r.findings) &&
    r.findings.every((f: any) => typeof f?.rule === 'string' && typeof f?.severity === 'string');
  if (valid) findings = r.findings;
  else throw new Error('invalid');
} catch {
  fail('Invalid or unsuccessful architecture result');
}
if (findings.some((f) => f.rule === 'ARCH-EXCEPTION-PENDING-REVIEW')) {
  console.error('Architecture exception requires actual human review; approval is not verified.');
}
if (integration)
  fail('Integration blocked: no review platform or verifiable human approval is available.');
console.log('Local checks completed; human review and integration authorization are not verified.');
