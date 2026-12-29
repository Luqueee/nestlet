// `bun run guest:pin [--arch aarch64] [DIR]` writes the sizes and digests of DIR's guest files into guest-assets.json;
// `bun run guest:check [--arch aarch64] [DIR]` fails when they differ from it. DIR defaults to where guest:build
// leaves that architecture: dist/guest/<manifest version>, with /aarch64 for that one. Only those files are looked at.
import { root } from '../lib/root';
import { fail } from '../lib/tools';
import { type Manifest, manifestPath, measure, readManifest, renderManifest } from './manifest';

const args = Bun.argv.slice(2);
const check = args[0] === '--check';
if (check) args.shift();
const arm = args[0] === '--arch' && args[1] === 'aarch64';
if (arm) args.splice(0, 2);
if (args.length > 1 || args[0]?.startsWith('--'))
  fail('Usage: bun run guest:pin [--arch aarch64] [DIR]  |  bun run guest:check [--arch aarch64] [DIR]', 2);
const key = arm ? 'aarch64_files' : 'files';

const current = JSON.parse(await Bun.file(manifestPath).text()) as Manifest; // placeholders are fine to pin over
const dir = args[0] ?? `${root}/dist/guest/${current.version}${arm ? '/aarch64' : ''}`;
const measured = await measure(dir, key);

if (check) {
  const pinned = (await readManifest())[key];
  const bad = measured.filter((f, i) => f.size !== pinned[i].size || f.sha256 !== pinned[i].sha256);
  for (const f of bad) {
    const p = pinned.find((x) => x.name === f.name)!;
    console.error(`${f.name}: built ${f.size} B ${f.sha256}, guest-assets.json has ${p.size} B ${p.sha256}`);
  }
  if (bad.length)
    fail(`guest-assets.json does not match the built assets; run \`bun run guest:pin${arm ? ' --arch aarch64' : ''}\` and commit it`);
  console.log(`guest-assets.json matches ${dir}`);
} else {
  await Bun.write(manifestPath, renderManifest({ ...current, [key]: measured }));
  for (const f of measured) console.log(`${f.sha256}  ${String(f.size).padStart(9)}  ${f.name}`);
}
