// Version arithmetic and the text edits of `release:prepare`, without I/O so they are testable.

/** `X.Y.Z` with no leading zeros, nothing else (no `v`, no prerelease). */
export function parseVersion(text: string): [number, number, number] {
  const m = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(text);
  if (!m) throw new Error(`${JSON.stringify(text)} is not a version X.Y.Z`);
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

/** A host version: `X.Y.Z`, or `X.Y.Z-dev.N` with N from 1, which sorts before its final `X.Y.Z`. */
export function parseHostVersion(text: string): [number, number, number, number] {
  const m = /^(.+)-dev\.([1-9]\d*)$/.exec(text);
  try {
    return [...parseVersion(m?.[1] ?? text), m ? Number(m[2]) : Infinity];
  } catch {
    throw new Error(`${JSON.stringify(text)} is not a version X.Y.Z or X.Y.Z-dev.N`);
  }
}

/** The host version whose engine an SDK release takes, from nestlet-runtime's Cargo.toml; it must be stable. */
export function sdkHostVersion(cargoToml: string): string {
  const host = /^version = "([^"]+)"/m.exec(cargoToml)?.[1];
  if (!host) throw new Error('nestlet-runtime has no version');
  if (parseHostVersion(host)[3] !== Infinity)
    throw new Error(`the host is at the development version ${host}: an SDK release needs a stable host, release it first`);
  return host;
}

/** Refuses `next` unless it is greater than `current`: a published version is never reused. */
export function checkNewer(current: string, next: string): void {
  const [a, b] = [parseHostVersion(current), parseHostVersion(next)];
  const i = a.findIndex((n, k) => n !== b[k]);
  if (i === -1 || b[i] < a[i]) throw new Error(`${next} is not greater than the current ${current}`);
}

/**
 * A workspace crate's Cargo.toml at `to`: the `[package]` version and every `version = "=<from>"`
 * pin on another workspace crate. Refuses a manifest whose package version is not `from`.
 */
export function bumpCargoToml(text: string, from: string, to: string): string {
  const pkg = /^(\[package\][^[]*?^version = ")([^"]+)(")/m;
  const found = pkg.exec(text)?.[2];
  if (found !== from) throw new Error(`package version is ${found ?? 'missing'}, expected ${from}`);
  return text.replace(pkg, `$1${to}$3`).replaceAll(`version = "=${from}"`, `version = "=${to}"`);
}

/** guest-assets.json at `to`; the digests are repinned afterwards from the rebuilt assets. */
export function bumpManifest(text: string, from: string, to: string): string {
  const field = `"version": "${from}"`;
  if (!text.includes(field)) throw new Error(`guest-assets.json is not at ${from}`);
  return text.replace(field, `"version": "${to}"`);
}

/** The package.json text of the TypeScript SDK with its engine package pinned to `version`, exactly. */
export function pinNpmEngine(text: string, version: string, manifestSha256: string, addonSha256: string): string {
  parseVersion(version);
  for (const digest of [manifestSha256, addonSha256])
    if (!/^[0-9a-f]{64}$/.test(digest)) throw new Error('engine pins must be SHA-256 digests');
  const pkg = JSON.parse(text) as {
    optionalDependencies?: Record<string, string>;
    nestletEmbedded?: { version: string; manifestSha256: string; addonSha256: string };
  };
  pkg.optionalDependencies = { ...pkg.optionalDependencies, '@nestlet/engine-linux-x64': version };
  pkg.nestletEmbedded = { version, manifestSha256, addonSha256 };
  return `${JSON.stringify(pkg, null, 2)}\n`;
}

export interface PythonEngine {
  version: string;
  manifestSha256: string;
  librarySha256: string;
}

/** The text of `_engine_pin.py` in the Python SDK. */
export function pythonEnginePin(engine: PythonEngine): string {
  parseHostVersion(engine.version);
  for (const digest of [engine.manifestSha256, engine.librarySha256])
    if (!/^[0-9a-f]{64}$/.test(digest)) throw new Error('engine pins must be SHA-256 digests');
  return [
    '"""The engine this package embeds. Written by `release:prepare sdk`; do not edit."""',
    '',
    `VERSION = "${engine.version}"`,
    `MANIFEST_SHA256 = "${engine.manifestSha256}"`,
    `LIBRARY_SHA256 = "${engine.librarySha256}"`,
    '',
  ].join('\n');
}

/** What an `_engine_pin.py` says; a digest it lacks is empty. */
export function pythonEngine(text: string): PythonEngine {
  const value = (name: string) => new RegExp(`^${name} = "([^"]*)"$`, 'm').exec(text)?.[1] ?? '';
  return {
    version: value('VERSION'),
    manifestSha256: value('MANIFEST_SHA256'),
    librarySha256: value('LIBRARY_SHA256'),
  };
}

/** The text of the Python SDK's pyproject.toml at `version`. */
export function bumpPyproject(text: string, version: string): string {
  const field = /^(\[project\][^[]*?^version = ")[^"]+(")/m;
  if (!field.test(text)) throw new Error('pyproject.toml has no project version');
  return text.replace(field, `$1${version}$2`);
}

/** The digest in a `.sha256` file of the engine release (`<hex>  <file name>`). */
export function engineDigest(text: string, file: string): string {
  const m = /^([0-9a-f]{64})  (\S+)\s*$/.exec(text);
  if (!m || m[2] !== file) throw new Error(`${file}.sha256 does not name ${file}`);
  return m[1];
}
