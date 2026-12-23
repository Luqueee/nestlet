// The engine inside the Python package (sdks/python/src/nestlet/_engine).
//   bun scripts/engine/embed-python.ts --dev ENGINE_DIR LIBRARY
//       puts a local engine in the source tree and pins it; do not commit that pin
//   bun scripts/engine/embed-python.ts WHEEL ENGINE_TAR_GZ LIBRARY OUT
//       makes the Linux wheel of a release from the plain one, the published engine and
//       libnestlet_ffi.so, writes both to OUT and checks them; needs uv, and the network once
// The digests a release accepts are the ones of _engine_pin.py inside the plain wheel. The caller
// verifies the attestations of the engine and the library.
import { cp, mkdir, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';
import { isDir, isRegular, ls } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { root } from '../lib/root';
import { exec, output } from '../lib/run';
import { fail } from '../lib/tools';
import { type PythonEngine, pythonEngine, pythonEnginePin } from '../release/version';

const platform = 'manylinux_2_28_x86_64';
const maxWheel = 90_000_000; // PyPI refuses a file above 100 MB
const python = join(root, 'sdks/python');
const args = Bun.argv.slice(2);

async function must(cmd: string[], cwd?: string): Promise<void> {
  if ((await exec(cmd, { cwd, env: { SOURCE_DATE_EPOCH: '1765756800' } })).status)
    fail(`failed: ${cmd.join(' ')}`);
}

/** Copies the engine without the Node addon, and the library, after checking every file. */
async function embed(engine: string, library: string, target: string): Promise<PythonEngine> {
  const manifest = JSON.parse(await Bun.file(join(engine, 'MANIFEST.json')).text()) as {
    version: string;
    platform: string;
    files: Record<string, string>;
  };
  if (manifest.platform !== 'linux-x86_64' || !manifest.files.NOTICE || !manifest.files['SOURCES.txt'])
    fail('the manifest is not that of a complete Linux x86-64 engine');
  for (const [name, digest] of Object.entries(manifest.files)) {
    if (!/^[a-zA-Z0-9][a-zA-Z0-9._-]*(\/[a-zA-Z0-9][a-zA-Z0-9._-]*)*$/.test(name)) fail(`invalid manifest entry ${name}`);
    const file = join(engine, name);
    if (!(await isRegular(file)) || (await sha256File(file)) !== digest) fail(`invalid engine file ${name}`);
  }
  if (!(await isRegular(library))) fail('the library is not a regular file');
  await rm(target, { recursive: true, force: true });
  await mkdir(join(target, 'lib'), { recursive: true });
  for (const name of ['MANIFEST.json', ...Object.keys(manifest.files)]) await cp(join(engine, name), join(target, name));
  await cp(library, join(target, 'lib/libnestlet_ffi.so'));
  return {
    version: manifest.version,
    manifestSha256: await sha256File(join(target, 'MANIFEST.json')),
    librarySha256: await sha256File(join(target, 'lib/libnestlet_ffi.so')),
  };
}

async function release(plain: string, archive: string, library: string, out: string, work: string): Promise<void> {
  const uv = ['uv', 'run', '--project', python, '--locked', '--quiet'];
  await mkdir(join(work, 'engine'));
  await must(['tar', '-xzf', archive, '-C', join(work, 'engine')]);
  await must([...uv, 'wheel', 'unpack', plain, '--dest', join(work, 'wheel')]);
  const unpacked = join(work, 'wheel', ls(join(work, 'wheel'))[0]!);
  if (await isDir(join(unpacked, 'nestlet/_engine'))) fail(`${plain} already has an engine`);
  const wanted = pythonEngine(await Bun.file(join(unpacked, 'nestlet/_engine_pin.py')).text());
  const found = await embed(join(work, 'engine'), library, join(unpacked, 'nestlet/_engine'));
  for (const key of ['version', 'manifestSha256', 'librarySha256'] as const)
    if (found[key] !== wanted[key]) fail(`${key} is ${found[key]}, but the package pins ${wanted[key] || 'nothing'}`);
  const info = join(unpacked, ls(unpacked).find((name) => name.endsWith('.dist-info'))!, 'WHEEL');
  const text = await Bun.file(info).text();
  const tagged = text
    .replace('Root-Is-Purelib: true', 'Root-Is-Purelib: false')
    .replace('Tag: py3-none-any', `Tag: py3-none-${platform}`);
  if (!tagged.includes('Purelib: false') || !tagged.includes(platform)) fail(`${plain} is not a py3-none-any wheel`);
  await Bun.write(info, tagged);
  await mkdir(out, { recursive: true });
  await must([...uv, 'wheel', 'pack', unpacked, '--dest-dir', out]);
  await cp(plain, join(out, basename(plain)));

  const version = basename(plain).split('-')[1]!;
  const names = [`nestlet-${version}-py3-none-any.whl`, `nestlet-${version}-py3-none-${platform}.whl`];
  if (ls(out).join() !== names.sort().join()) fail(`${out} must hold only ${names.join(' and ')}, not ${ls(out).join(', ')}`);
  for (const name of names)
    if (Bun.file(join(out, name)).size > maxWheel) fail(`${name} is larger than ${maxWheel} bytes`);

  // Installers must take the engine where it runs, and the plain wheel everywhere else.
  const local = ['--no-deps', '--no-index', '--find-links', out, `nestlet==${version}`];
  for (const [target, engine] of [
    ['x86_64-manylinux_2_28', true],
    ['x86_64-manylinux_2_40', true],
    ['x86_64-manylinux_2_17', false],
    ['x86_64-unknown-linux-musl', false],
    ['aarch64-unknown-linux-gnu', false],
    ['aarch64-apple-darwin', false],
  ] as const) {
    const site = join(work, `site-${target}`);
    await must(['uv', 'pip', 'install', '--quiet', '--target', site, '--python-platform', target, ...local]);
    if ((await isDir(join(site, 'nestlet/_engine'))) !== engine)
      fail(`${target} must install the wheel ${engine ? 'with' : 'without'} the engine`);
  }

  // As a user installs it: the dependencies come from the network once, and then nothing does.
  const [linux] = names.filter((name) => name.includes(platform));
  for (const [name, offline] of [['online', []], ['offline', ['--offline']]] as const) {
    const venv = join(work, name);
    await must(['uv', 'venv', '--quiet', venv]);
    await must(['uv', 'pip', 'install', '--quiet', ...offline, '--python', venv, join(out, linux!)]);
  }
  const loaded = await output([join(work, 'offline/bin/python'), '-I', '-c', [
    'import hashlib, json, sys',
    'from nestlet import _embedded, _engine_pin, _native',
    'digest = lambda name: hashlib.sha256((_embedded.ENGINE / name).read_bytes()).hexdigest()',
    'assert digest("MANIFEST.json") == _engine_pin.MANIFEST_SHA256',
    'files = json.loads((_embedded.ENGINE / "MANIFEST.json").read_text())["files"]',
    'assert [name for name in files if digest(name) != files[name]] == []',
    // Loading checks the digest and the ABI version.
    '_native.load(str(_embedded.ENGINE / "lib/libnestlet_ffi.so"), _engine_pin.LIBRARY_SHA256)',
    'print(_engine_pin.VERSION, "grpc" in sys.modules)',
  ].join('\n')]);
  if (loaded !== `${wanted.version} False`) fail(`the installed package does not load its engine: ${loaded}`);
  for (const name of names) console.log(`${await sha256File(join(out, name))}  ${name}`);
}

if (args[0] === '--dev' && args.length === 3) {
  const pin = await embed(resolve(args[1]!), resolve(args[2]!), join(python, 'src/nestlet/_engine'));
  await Bun.write(join(python, 'src/nestlet/_engine_pin.py'), pythonEnginePin(pin));
} else if (args.length === 4 && !args[0]!.startsWith('-')) {
  const [plain, archive, library, out] = args.map((path) => resolve(path)) as [string, string, string, string];
  const work = await mkdtemp(join(tmpdir(), 'nestlet-wheel-'));
  process.on('exit', () => void Bun.spawnSync(['rm', '-rf', work]));
  await release(plain, archive, library, out, work);
} else {
  fail('Usage: bun scripts/engine/embed-python.ts --dev ENGINE_DIR LIBRARY | WHEEL ENGINE_TAR_GZ LIBRARY OUT', 2);
}
