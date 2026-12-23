// Builds nestlet-net (helpers/net): `bun run net:build [TARGET...]`, by default for the systems that ship it.
// It writes dist/net/<target>/nestlet-net[.exe] and the NOTICE with the licence texts of what is inside.
import { readdir } from 'node:fs/promises';
import { mkdirp, rmrf } from '../lib/fs';
import { root } from '../lib/root';
import { output, Steps } from '../lib/run';
import { fail, requireTools } from '../lib/tools';

const targets: Record<string, { GOOS: string; GOARCH: string; name: string }> = {
  'aarch64-macos': { GOOS: 'darwin', GOARCH: 'arm64', name: 'nestlet-net' },
  'x86_64-windows': { GOOS: 'windows', GOARCH: 'amd64', name: 'nestlet-net.exe' },
  // No package has it: Linux hosts use passt. The tests with real guests run it.
  'x86_64-linux': { GOOS: 'linux', GOARCH: 'amd64', name: 'nestlet-net' },
};

const asked = Bun.argv.slice(2);
if (asked.some((target) => !(target in targets)))
  fail(`Usage: bun run net:build [${Object.keys(targets).join('|')}]...`, 2);
requireTools(['go']);
const steps = new Steps((step, status) => `nestlet-net build failed at: ${step} (exit ${status})`);
const cwd = `${root}/helpers/net`;

async function licences(title: string, dir: string): Promise<string> {
  const files = (await readdir(dir))
    .filter((file) => /^(LICENSE|COPYING|COPYRIGHT|NOTICE)([._-].*)?$/i.test(file))
    .sort();
  if (!files.length) fail(`${title} has no licence file in ${dir}`);
  const texts = await Promise.all(
    files.map(async (file) => `${file}:\n${await Bun.file(`${dir}/${file}`).text()}`),
  );
  const rule = '='.repeat(78);
  return `\n${rule}\n${title}\n${rule}\n${texts.join('\n')}`;
}

for (const target of asked.length ? asked : ['aarch64-macos', 'x86_64-windows']) {
  const { name, ...platform } = targets[target];
  const env = { ...platform, CGO_ENABLED: '0' };
  const out = `${root}/dist/net/${target}`;
  await rmrf(out);
  await mkdirp(out);
  await steps.run(
    target,
    ['go', 'build', '-trimpath', '-mod=readonly', '-ldflags=-s -w', '-o', `${out}/${name}`, '.'],
    { cwd, env },
  );
  const format = '{{with .Module}}{{if not .Main}}{{.Path}} {{.Version}}\t{{.Dir}}{{end}}{{end}}';
  const list = await output(['go', 'list', '-deps', '-f', format, '.'], { cwd, env });
  const modules = [...new Set(list.split('\n').filter(Boolean))].sort();
  if (!modules.length) fail(`go list names no module for ${target}`);
  const goroot = await output(['go', 'env', 'GOROOT'], { cwd });
  const texts = [await licences(`Go ${await output(['go', 'env', 'GOVERSION'], { cwd })}`, goroot)];
  for (const module of modules) {
    const [title, dir] = module.split('\t');
    texts.push(await licences(title, dir));
  }
  await Bun.write(
    `${out}/NOTICE`,
    `nestlet-net contains the Go runtime and standard library, and these Go modules.\n${texts.join('')}`,
  );
  console.log(`${out}: ${name}, NOTICE of ${modules.length} modules`);
}
