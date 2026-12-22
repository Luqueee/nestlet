// guest-assets.json is what `nestlet daemon install` verifies: it must be well formed and pin real files.
import { expect, test } from 'bun:test';
import { guestFiles, parseManifest, readManifest, renderManifest } from '../guest/manifest';
import { root } from '../lib/root';

const good = () => ({
  version: '0.1.0',
  base_url: 'https://example.test/v{version}/',
  files: guestFiles.map((name) => ({ name, size: 1, sha256: 'ab'.repeat(32) })),
});
const bad = (edit: (m: ReturnType<typeof good>) => void) => {
  const m = good();
  edit(m);
  return () => parseManifest(JSON.stringify(m));
};

test('the checked-in manifest is valid, for the crate version and not a placeholder', async () => {
  const m = await readManifest();
  const crate = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
  expect(crate).toContain(`version = "${m.version}"`);
});

test('malformed manifests are refused', () => {
  expect(parseManifest(JSON.stringify(good()))).toEqual(good());
  expect(bad((m) => m.files.pop())).toThrow('must list exactly');
  expect(bad((m) => (m.files[0].sha256 = '0'.repeat(64)))).toThrow('real lowercase digest');
  expect(bad((m) => (m.files[1].sha256 = 'AB'.repeat(32)))).toThrow('real lowercase digest');
  expect(bad((m) => (m.files[2].size = 0))).toThrow('positive integer');
  expect(bad((m) => (m.base_url = 'https://example.test/v/'))).toThrow('{version}');
  expect(bad((m) => ((m as Record<string, unknown>).extra = 1))).toThrow('unexpected keys');
});

test('the rendered file parses back', () => {
  expect(parseManifest(renderManifest(good()))).toEqual(good());
});
