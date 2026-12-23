// Refuses an SDK version too small for the API changes since the last release.
//   bun run release:check-sdk <version>
// Base: the highest tag sdks/go/v*. The SDKs share the version, so each is compared with that base:
//   Go          gorelease (needs `bun run setup:ci gorelease`) between the base on the module proxy and
//               the working tree of sdks/go
//   TypeScript  the type surface of `npm pack nestlet@<base>` against a fresh build of sdks/typescript
//               (needs its `npm ci`, and what its build needs: buf); see sdk-api-lib.ts for the rule
//   Python      griffe (needs uv) between the tag and the working tree of sdks/python
// An incompatible change needs the next minor (0.x) or major; anything else, any greater version.
// Exit 0 ok, 1 version too small, 2 usage or not greater than the base, 3 a check could not run.
import { cpSync, mkdtempSync, rmSync } from 'node:fs';
import { root } from '../lib/root';
import { exec, output } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { type Report, atLeast, diffSurface, highestTag, minimumVersion, parseGorelease, pythonReport, readSurface, worst } from './sdk-api-lib';
import { checkNewer, parseVersion } from './version';

const usage = 'Usage: bun run release:check-sdk <version>';
const [version, ...rest] = Bun.argv.slice(2);
if (!version || rest.length) fail(usage, 2);
try {
  parseVersion(version);
} catch (error) {
  fail(`${(error as Error).message}\n${usage}`, 2);
}
process.chdir(root);

const tagged = async () => (await output(['git', 'tag', '-l', 'sdks/go/v*'])).split('\n');
let base = highestTag(await tagged(), 'sdks/go/v');
if (!base) {
  await exec(['git', 'fetch', '--tags', '--force', '--quiet', 'origin']);
  base = highestTag(await tagged(), 'sdks/go/v');
}
if (!base) fail('no released tag sdks/go/v* (git fetch --tags)', 3);
try {
  checkNewer(base, version);
} catch (error) {
  fail((error as Error).message, 2);
}

async function goReport(): Promise<Report> {
  requireTools(['gorelease']);
  // gorelease refuses a repository with uncommitted changes, which is the state of a release in the making:
  // it judges a copy of the module outside git (it reads the base from the module proxy).
  const copy = mkdtempSync(`${Bun.env.TMPDIR || '/tmp'}/sdk-api-go.`);
  cpSync('sdks/go', copy, { recursive: true });
  // No -version: with it gorelease asks the proxy for the proposed version, which is not tagged yet, and
  // the proxy then answers 404 for that version for about an hour after the tag exists.
  const { stdout, stderr } = await exec(['gorelease', `-base=v${base}`], { cwd: copy, stdout: 'pipe', stderr: 'pipe' }).finally(() =>
    rmSync(copy, { recursive: true, force: true }),
  );
  // gorelease exits 1 for a change it finds incompatible, which this check judges itself; no summary means it did not run.
  if (!`${stdout}${stderr}`.includes('# summary')) fail(`gorelease failed:\n${stdout}${stderr}`, 3);
  return parseGorelease(`${stdout}\n${stderr}`);
}

async function tsReport(): Promise<Report> {
  requireTools(['npm', 'tar']);
  const scratch = `${Bun.env.TMPDIR || '/tmp'}/sdk-api.${crypto.randomUUID().slice(0, 10)}`;
  try {
    const run = async (cmd: string[], cwd?: string) => {
      const { status, stdout, stderr } = await exec(cmd, { cwd, stdout: 'pipe', stderr: 'pipe' });
      if (status) fail(`${cmd.join(' ')} failed (exit ${status}):\n${stdout}${stderr}`, 3);
    };
    await run(['mkdir', '-p', scratch]);
    await run(['npm', 'pack', `nestlet@${base}`, '--pack-destination', scratch], scratch);
    await run(['tar', 'xzf', `${scratch}/nestlet-${base}.tgz`, '-C', scratch]);
    await run(['npm', 'run', 'build'], 'sdks/typescript');
    const entries = async (dir: string) => {
      const { exports } = (await Bun.file(`${dir}/package.json`).json()) as { exports: Record<string, { types: string }> };
      return Object.fromEntries(Object.entries(exports).map(([entry, { types }]) => [entry, types]));
    };
    const typescript = `${root}/sdks/typescript/package.json`;
    const before = readSurface(typescript, `${scratch}/package`, await entries(`${scratch}/package`));
    const dir = `${root}/sdks/typescript`;
    return diffSurface(before, readSurface(typescript, dir, await entries(dir)));
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

requireTools(['uv']);
const python = await pythonReport(root, `sdks/go/v${base}`).catch((error: Error) => fail(error.message, 3));
const reports = { Go: await goReport(), TypeScript: await tsReport(), Python: python };
const shown = 12;
for (const [sdk, { verdict, changes }] of Object.entries(reports)) {
  console.log(`${sdk}: base ${base}, ${verdict}, minimum ${minimumVersion(base, verdict)}`);
  for (const change of changes.slice(0, shown)) console.log(`  ${change}`);
  if (changes.length > shown) console.log(`  ... and ${changes.length - shown} more`);
}
const minimum = minimumVersion(base, worst(Object.values(reports).map((r) => r.verdict)));
if (!atLeast(version, minimum)) {
  const culprits = Object.entries(reports).filter(([, r]) => r.verdict === 'incompatible').map(([sdk]) => sdk);
  fail(`${version} is too small: incompatible API changes in ${culprits.join(' and ')} since ${base} need at least ${minimum}`);
}
console.log(`${version} is valid (minimum ${minimum})`);
