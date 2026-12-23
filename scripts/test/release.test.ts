// `release:prepare` must move every crate together and never reuse or skip back a version.
import { expect, test } from 'bun:test';
import { root } from '../lib/root';
import {
  bumpCargoToml, bumpManifest, bumpPyproject, checkNewer, parseHostVersion, parseVersion, pinNpmEngine, pythonEngine, pythonEnginePin, sdkHostVersion,
} from '../release/version';

const crate = `[package]
name = "nestlet-runtime"
version = "0.2.3"
edition = "2024"

[dependencies]
nestlet-protocol = { path = "../nestlet-protocol", version = "=0.2.3" }
prost = { version = "0.2.3" }
`;

test('a crate moves its own version and its workspace pins, nothing else', () => {
  const out = bumpCargoToml(crate, '0.2.3', '0.2.4');
  expect(out).toContain('\nversion = "0.2.4"\n');
  expect(out).toContain('version = "=0.2.4" }');
  // A registry dependency that happens to share the number is not a workspace pin.
  expect(out).toContain('prost = { version = "0.2.3" }');
  expect(() => bumpCargoToml(crate, '0.2.2', '0.2.4')).toThrow('package version is 0.2.3, expected 0.2.2');
});

test('every checked-in crate is at the runtime version, so a bump moves them all', async () => {
  const runtime = await Bun.file(`${root}/crates/nestlet-runtime/Cargo.toml`).text();
  const current = /^version = "([^"]+)"/m.exec(runtime)![1];
  for (const path of new Bun.Glob('crates/*/Cargo.toml').scanSync(root)) {
    const out = bumpCargoToml(await Bun.file(`${root}/${path}`).text(), current, '99.0.0');
    expect(out).not.toContain(`"=${current}"`);
  }
  const manifest = await Bun.file(`${root}/crates/nestlet-runtime/guest-assets.json`).text();
  expect(bumpManifest(manifest, current, '99.0.0')).toContain('"version": "99.0.0"');
});

test('npm engine pins both release assets and its exact platform package', () => {
  const manifest = 'a'.repeat(64), addon = 'b'.repeat(64);
  const pkg = JSON.parse(pinNpmEngine('{"name":"nestlet"}', '0.6.1', manifest, addon));
  expect(pkg.nestletEmbedded).toEqual({ version: '0.6.1', manifestSha256: manifest, addonSha256: addon });
  expect(pkg.optionalDependencies['@nestlet/engine-linux-x64']).toBe('0.6.1');
  expect(() => pinNpmEngine('{}', '0.6.1', 'bad', addon)).toThrow('SHA-256');
});

test('the Python package moves its own version only, and shares it with npm', async () => {
  const text = await Bun.file(`${root}/sdks/python/pyproject.toml`).text();
  const { version } = await Bun.file(`${root}/sdks/typescript/package.json`).json();
  const field = `\nversion = "${version}"\n`;
  expect(text).toContain(field);
  expect(bumpPyproject(text, '99.0.0')).toBe(text.replace(field, '\nversion = "99.0.0"\n'));
  expect(() => bumpPyproject('[tool.x]\nversion = "1.0.0"\n', '99.0.0')).toThrow('no project version');
});

test('the Python engine pin reads back, and refuses a missing digest', () => {
  const pin = { version: '0.7.1', manifestSha256: 'a'.repeat(64), librarySha256: 'b'.repeat(64) };
  expect(pythonEngine(pythonEnginePin(pin))).toEqual(pin);
  expect(() => pythonEnginePin({ ...pin, librarySha256: '' })).toThrow('SHA-256');
});

test('development versions sort by number and before their final version', () => {
  const order = ['0.7.0', '0.7.1-dev.1', '0.7.1-dev.2', '0.7.1-dev.10', '0.7.1', '0.8.0-dev.1'];
  for (let i = 1; i < order.length; i++) {
    expect(() => checkNewer(order[i - 1], order[i])).not.toThrow();
    expect(() => checkNewer(order[i], order[i - 1])).toThrow('not greater');
    expect(() => checkNewer(order[i], order[i])).toThrow('not greater');
  }
  for (const bad of ['0.7.1-dev', '0.7.1-dev.0', '0.7.1-dev.01', '0.7.1-rc.1', '0.7-dev.1', 'v0.7.1-dev.1', '0.7.1-dev.1-dev.2'])
    expect(() => parseHostVersion(bad)).toThrow('is not a version');
});

test('an SDK release takes a stable host only', () => {
  expect(sdkHostVersion(crate)).toBe('0.2.3');
  expect(() => sdkHostVersion(crate.replace('0.2.3', '0.2.4-dev.1'))).toThrow('needs a stable host');
  expect(() => parseVersion('0.2.4-dev.1')).toThrow('is not a version');
});

test('versions are X.Y.Z and only move forward', () => {
  expect(parseVersion('0.10.2')).toEqual([0, 10, 2]);
  for (const bad of ['v0.2.4', '0.2', '0.2.4-rc.1', '01.2.3', ''])
    expect(() => parseVersion(bad)).toThrow('is not a version');
  expect(() => checkNewer('0.2.3', '0.2.4')).not.toThrow();
  expect(() => checkNewer('0.2.3', '0.10.0')).not.toThrow();
  expect(() => checkNewer('0.2.3', '0.2.3')).toThrow('not greater');
  expect(() => checkNewer('0.10.0', '0.9.9')).toThrow('not greater');
  expect(() => bumpManifest('{"version": "0.2.2"}', '0.2.3', '0.2.4')).toThrow('not at 0.2.3');
});
