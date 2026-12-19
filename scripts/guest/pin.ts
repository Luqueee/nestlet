// `bun run guest:pin [DIR]` writes the sizes and digests of DIR's four files into guest-assets.json;
// `bun run guest:check [DIR]` fails when they differ from it. DIR defaults to dist/guest/<manifest version>.
import { root } from '../lib/root';
import { fail } from '../lib/tools';
import { type Manifest, manifestPath, measure, readManifest, renderManifest } from './manifest';

const args = Bun.argv.slice(2);
const check = args[0] === '--check';
if (check) args.shift();
if (args.length > 1) fail('Usage: bun run guest:pin [DIR]  |  bun run guest:check [DIR]', 2);

const current = JSON.parse(await Bun.file(manifestPath).text()) as Manifest; // placeholders are fine to pin over
const dir = args[0] ?? `${root}/dist/guest/${current.version}`;
const measured = await measure(dir);

if (check) {
  const pinned = await readManifest();
  const bad = measured.filter((f, i) => f.size !== pinned.files[i].size || f.sha256 !== pinned.files[i].sha256);
  for (const f of bad) {
    const p = pinned.files.find((x) => x.name === f.name)!;
    console.error(`${f.name}: built ${f.size} B ${f.sha256}, guest-assets.json has ${p.size} B ${p.sha256}`);
  }
  if (bad.length) fail('guest-assets.json does not match the built assets; run `bun run guest:pin` and commit it');
  console.log(`guest-assets.json matches ${dir}`);
} else {
  await Bun.write(manifestPath, renderManifest({ ...current, files: measured }));
  for (const f of measured) console.log(`${f.sha256}  ${String(f.size).padStart(9)}  ${f.name}`);
}
