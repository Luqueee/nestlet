// Prepare a release in the working tree; review, commit and open the pull request by hand.
//   bun run release:prepare host <version>   every crate in crates/ and their `=` pins, Cargo.lock,
//                                            guest-assets.json, then guest:build, guest:pin, guest:check
//                                            for x86-64 and aarch64 (needs Docker; after the merge, tag v<version>;
//                                            X.Y.Z-dev.N is a development version, a GitHub prerelease)
//   bun run release:prepare sdk <version>    sdks/typescript/package.json, sdks/python/pyproject.toml and their
//                                            locks, and the engine pins (the published engine and C library of
//                                            the host version in the tree; after the merge, run the sdk-release
//                                            workflow, which also tags the Go module)
import { lstat, mkdtemp, mkdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { Steps, exec } from '../lib/run';
import { fail, requireTools } from '../lib/tools';
import {
  bumpCargoToml, bumpManifest, bumpPyproject, checkNewer, engineDigest, parseHostVersion, parseVersion, pinNpmEngine, pythonEnginePin, sdkHostVersion,
} from './version';

const usage = 'Usage: bun run release:prepare host|sdk <version>';
const [kind, version, ...rest] = Bun.argv.slice(2);
if (!['host', 'sdk'].includes(kind) || !version || rest.length) fail(usage, 2);
try {
  if (kind === 'host') parseHostVersion(version);
  else parseVersion(version);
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
  requireTools(['npm', 'tar', 'gh', 'uv']);
  const pkg = JSON.parse(await Bun.file('sdks/typescript/package.json').text()) as { version: string };
  check(pkg.version);
  // An SDK release needs the engine of the host version it is compatible with, published already.
  let host: string;
  try {
    host = sdkHostVersion(await Bun.file('crates/nestlet-runtime/Cargo.toml').text());
  } catch (error) {
    fail((error as Error).message, 2);
  }
  // The API changes since the last release must justify the bump; nothing is written otherwise.
  if ((await exec(['bun', 'release/sdk-api.ts', version], { cwd: 'scripts', stdout: 'inherit', stderr: 'inherit' })).status)
    fail(`release:prepare sdk ${version}: refused by release:check-sdk`, 2);
  const pyproject = 'sdks/python/pyproject.toml';
  const bumped = bumpPyproject(await Bun.file(pyproject).text(), version);
  const engine = `nestlet-engine-${host}-x86_64-linux.tar.gz`;
  const library = `nestlet-ffi-${host}-x86_64-linux.so`;
  const digests: Record<string, string> = {};
  for (const file of [engine, library]) {
    const response = await fetch(`https://github.com/tinfra-dev/nestlet/releases/download/v${host}/${file}.sha256`);
    if (!response.ok) fail(`the release of host ${host} has no ${file} (${response.status}): release a host with it first`, 2);
    digests[file] = engineDigest(await response.text(), file);
  }
  const temp = await mkdtemp(join(tmpdir(), 'nestlet-release-'));
  let manifestSha256: string;
  let addonSha256: string;
  try {
    for (const [file, digest] of Object.entries(digests)) {
      const asset = await fetch(`https://github.com/tinfra-dev/nestlet/releases/download/v${host}/${file}`);
      if (!asset.ok) fail(`cannot download ${file} (${asset.status})`, 2);
      await Bun.write(join(temp, file), asset);
      if (await sha256File(join(temp, file)) !== digest) fail(`${file} does not match the release checksum`, 2);
      await steps.run(`verify the provenance of ${file}`, [
        'gh', 'attestation', 'verify', join(temp, file), '--repo', 'tinfra-dev/nestlet',
        '--signer-workflow', 'tinfra-dev/nestlet/.github/workflows/guest-assets.yml',
        '--source-ref', `refs/tags/v${host}`,
      ]);
    }
    const archive = join(temp, engine);
    const release = join(temp, 'release');
    const npm = join(temp, 'npm');
    await mkdir(release);
    await mkdir(npm);
    await steps.run('extract pinned engine assets', ['tar', '-xzf', archive, '-C', release, 'MANIFEST.json', 'lib/nestlet.node']);
    const packed = await exec([
      'npm', 'pack', `@nestlet/engine-linux-x64@${host}`, '--ignore-scripts',
      '--pack-destination', temp, '--registry=https://registry.npmjs.org', '--json',
    ], { stdout: 'pipe', stderr: 'pipe' });
    if (packed.status) fail(`cannot fetch the published engine package: ${packed.stderr}`, 2);
    const entries = JSON.parse(packed.stdout) as { filename: string }[];
    if (entries.length !== 1 || !entries[0].filename || entries[0].filename.includes('/'))
      fail('npm pack returned an invalid engine archive name', 2);
    await steps.run('extract npm engine assets', [
      'tar', '-xzf', join(temp, entries[0].filename), '-C', npm,
      'package/MANIFEST.json', 'package/lib/nestlet.node', 'package/package.json',
    ]);
    for (const file of ['MANIFEST.json', 'lib/nestlet.node']) {
      const expected = join(release, file);
      const published = join(npm, 'package', file);
      if (!(await lstat(expected)).isFile() || !(await lstat(published)).isFile())
        fail(`engine asset ${file} is not a regular file`, 2);
      if (await sha256File(expected) !== await sha256File(published))
        fail(`published npm engine ${file} differs from the attested release`, 2);
    }
    const manifest = JSON.parse(await Bun.file(join(release, 'MANIFEST.json')).text()) as { version: string; platform: string };
    const published = JSON.parse(await Bun.file(join(npm, 'package/package.json')).text()) as { version: string; name: string };
    if (manifest.version !== host || manifest.platform !== 'linux-x86_64' ||
      published.version !== host || published.name !== '@nestlet/engine-linux-x64')
      fail('engine manifest or npm package identity differs from the release', 2);
    manifestSha256 = await sha256File(join(release, 'MANIFEST.json'));
    addonSha256 = await sha256File(join(release, 'lib/nestlet.node'));
    await steps.run('materialize Go embedded runtime', ['bun', 'scripts/engine/embed-go.ts', host, archive]);
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
  await steps.run('npm version', ['npm', 'version', version, '--no-git-tag-version'], { cwd: 'sdks/typescript' });
  const pin = 'sdks/typescript/package.json';
  await Bun.write(pin, pinNpmEngine(await Bun.file(pin).text(), host, manifestSha256, addonSha256));
  // A cached answer from before the engine was published drops the optional engine without an error.
  await steps.run('package-lock.json', ['npm', 'install', '--package-lock-only', '--ignore-scripts', '--prefer-online', '--no-audit', '--no-fund'], { cwd: 'sdks/typescript' });
  await Bun.write(pyproject, bumped);
  await Bun.write('sdks/python/src/nestlet/_engine_pin.py', pythonEnginePin({ version: host, manifestSha256, librarySha256: digests[library] }));
  await steps.run('uv.lock', ['uv', 'lock'], { cwd: 'sdks/python' });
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
  for (const arch of [[], ['--arch', 'aarch64']])
    for (const task of ['guest:build', 'guest:pin', 'guest:check'])
      await steps.run([task, ...arch].join(' '), ['bun', 'run', task, ...arch], { cwd: 'scripts' });
  console.log(`crates ${current} -> ${version}: commit, merge, then tag v${version}`);
}
