// The one command for the checks over the API description under api/ (see api/README.md):
// reasons for every rule decision, buf format, buf lint, api-linter and buf breaking.
// Usage: bun run check:api
// Needs buf and api-linter on PATH (`bun run setup:ci buf api-linter`, or api/README.md).
// Environment: API_BASE  revision that `buf breaking` compares with (default origin/main);
//              API_BREAKING=skip  do not run `buf breaking` (the push to main: its pull request
//              already passed it).
import { root } from '../lib/root';
import { exec, output, Steps } from '../lib/run';
import { fail, pins, requireTools, requireVersion } from '../lib/tools';

process.chdir(root);
const steps = new Steps((step, status) => `API checks failed at: ${step} (exit ${status})`);
requireTools(['buf', 'api-linter']);
await requireVersion(['buf', '--version'], pins.buf, `buf ${pins.buf} required`);
await requireVersion(
  ['api-linter', '--version'],
  `api-linter ${pins.apiLinter}`,
  `api-linter ${pins.apiLinter} required`,
);

await steps.run('reasons for rule decisions', [process.execPath, 'scripts/check/reasons.ts']);
await steps.run('reasons check fixtures', [
  process.execPath,
  'test',
  'scripts/test/reasons.test.ts',
]);
await steps.run('buf format', ['buf', 'format', '--diff', '--exit-code']);
await steps.run('buf lint', ['buf', 'lint']);

// Same proto root as protoc (`-I api`): every import is a path from api/.
steps.begin('api-linter');
const api = `${root}/api`;
const scan = (pattern: string) => [...new Bun.Glob(pattern).scanSync(api)].sort();
const protos = [...scan('nestlet/*.proto'), ...scan('nestlet/*/v1/*.proto')];
const linter = await exec(
  ['api-linter', '--config', '../api-linter.yaml', '--set-exit-status', '-I', '.', ...protos],
  {
    cwd: api,
    stdout: 'pipe',
    stderr: 'pipe',
  },
);
if (linter.status) {
  const all = linter.stdout + linter.stderr;
  const kept = all
    .split('\n')
    .filter((l) => !/problems: \[\]$/.test(l) && !l.startsWith('- file_path:'));
  const shown = kept.some((l) => l !== '') ? kept.join('\n') : all;
  console.error(shown.replace(/\n$/, ''));
  process.exit(1);
}

if (Bun.env.API_BREAKING === 'skip') {
  console.log('==> buf breaking (skipped)');
} else {
  steps.begin('buf breaking');
  const base = Bun.env.API_BASE || 'origin/main';
  const known = await exec(['git', 'rev-parse', '--verify', '--quiet', `${base}^{commit}`], {
    stdout: 'ignore',
  });
  if (known.status) fail(`Unknown revision ${base} for buf breaking (fetch it, or set API_BASE)`);
  // The base may predate buf.yaml, so the config is given for both sides.
  const breaking = await exec([
    'buf',
    'breaking',
    '--against',
    `.git#ref=${base}`,
    '--against-config',
    'buf.yaml',
  ]);
  if (breaking.status) {
    const ack = (await output(['git', 'log', '--format=%B', `${base}..HEAD`]))
      .split('\n')
      .filter((l) => /^Breaking-API: ./.test(l))
      .join('\n');
    if (!ack) {
      fail(
        `Breaking changes against ${base}. A deliberate break is acknowledged by a commit trailer 'Breaking-API: <reason>' in ${base}..HEAD (api/README.md).`,
      );
    }
    console.log(`Breaking changes against ${base}, acknowledged: ${ack}`);
  }
}
console.log('API checks completed.');
