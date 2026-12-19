// Prepare a release in the working tree; review, commit and open the pull request by hand.
//   bun run release:prepare host <version>   every crate in crates/ and their `=` pins, Cargo.lock,
//                                            guest-assets.json, then guest:build, guest:pin, guest:check
//                                            (needs Docker; after the merge, tag v<version>)
//   bun run release:prepare sdk <version>    sdks/typescript/package.json and its lock (after the merge,
//                                            run the sdk-release workflow, which also tags the Go module)
import { root } from '../lib/root';
import { Steps, exec } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import { bumpCargoToml, bumpManifest, checkNewer, parseVersion } from './version';

const usage = 'Usage: bun run release:prepare host|sdk <version>';
const [kind, version, ...rest] = Bun.argv.slice(2);
if (!['host', 'sdk'].includes(kind) || !version || rest.length) fail(usage, 2);
try {
  parseVersion(version);
} catch (error) {
  fail(`${(error as Error).message}\n${usage}`, 2);
}
process.chdir(root);
const steps = new Steps((step, status) => `release:prepare failed at: ${step} (exit ${status})`);
const check = (current: string) => {
  try {
    checkNewer(current, version);
  } catch (error) {
    fail((error as Error).message, 2);
  }
};

if (kind === 'sdk') {
  requireTools(['npm']);
  const pkg = JSON.parse(await Bun.file('sdks/typescript/package.json').text()) as { version: string };
  check(pkg.version);
  // The API changes since the last release must justify the bump; nothing is written otherwise.
  if ((await exec(['bun', 'release/sdk-api.ts', version], { cwd: 'scripts', stdout: 'inherit', stderr: 'inherit' })).status)
    fail(`release:prepare sdk ${version}: refused by release:check-sdk`, 2);
  await steps.run('npm version', ['npm', 'version', version, '--no-git-tag-version'], { cwd: 'sdks/typescript' });
  console.log(`nestlet ${pkg.version} -> ${version}: commit, merge, then run the sdk-release workflow`);
} else {
  requireTools(['cargo', 'docker']);
  const runtime = await Bun.file('crates/nestlet-runtime/Cargo.toml').text();
  const current = /^version = "([^"]+)"/m.exec(runtime)?.[1] ?? fail('nestlet-runtime has no version');
  check(current);
  // Every edit is computed before any file is written, so a refused crate leaves the tree as it was.
  const edits: [string, string][] = [];
  for (const path of [...new Bun.Glob('crates/*/Cargo.toml').scanSync()].sort()) {
    try {
      edits.push([path, bumpCargoToml(await Bun.file(path).text(), current, version)]);
    } catch (error) {
      fail(`${path}: ${(error as Error).message}`);
    }
  }
  const manifest = 'crates/nestlet-runtime/guest-assets.json';
  try {
    edits.push([manifest, bumpManifest(await Bun.file(manifest).text(), current, version)]);
  } catch (error) {
    fail((error as Error).message);
  }
  for (const [path, text] of edits) await Bun.write(path, text);
  await steps.run('Cargo.lock', ['cargo', 'update', '--workspace', '--offline']);
  for (const task of ['guest:build', 'guest:pin', 'guest:check'])
    await steps.run(task, ['bun', 'run', task], { cwd: 'scripts' });
  console.log(`crates ${current} -> ${version}: commit, merge, then tag v${version}`);
}
