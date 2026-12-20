// Version arithmetic and the text edits of `release:prepare`, without I/O so they are testable.

/** `X.Y.Z` with no leading zeros, nothing else (no `v`, no prerelease). */
export function parseVersion(text: string): [number, number, number] {
  const m = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.exec(text);
  if (!m) throw new Error(`${JSON.stringify(text)} is not a version X.Y.Z`);
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

/** Refuses `next` unless it is greater than `current`: a published version is never reused. */
export function checkNewer(current: string, next: string): void {
  const [a, b] = [parseVersion(current), parseVersion(next)];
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

const goPin = /^const engineVersion = "[^"]*"\nconst engineSHA256 = "[^"]*"$/m;

/** sdks/go/src/engine_pin.go with the engine release the SDK downloads and the digest it must have. */
export function pinGoEngine(text: string, version: string, sha256: string): string {
  parseVersion(version);
  if (!/^[0-9a-f]{64}$/.test(sha256)) throw new Error(`${JSON.stringify(sha256)} is not a SHA-256`);
  if (!goPin.test(text)) throw new Error('engine_pin.go has no engineVersion and engineSHA256 lines');
  return text.replace(goPin, `const engineVersion = "${version}"\nconst engineSHA256 = "${sha256}"`);
}

/** The package.json text of the TypeScript SDK with its engine package pinned to `version`, exactly. */
export function pinNpmEngine(text: string, version: string): string {
  parseVersion(version);
  const pkg = JSON.parse(text) as { optionalDependencies?: Record<string, string> };
  pkg.optionalDependencies = { ...pkg.optionalDependencies, '@nestlet/engine-linux-x64': version };
  return `${JSON.stringify(pkg, null, 2)}\n`;
}

/** The digest in a `.sha256` file of the engine release (`<hex>  <file name>`). */
export function engineDigest(text: string, file: string): string {
  const m = /^([0-9a-f]{64})  (\S+)\s*$/.exec(text);
  if (!m || m[2] !== file) throw new Error(`${file}.sha256 does not name ${file}`);
  return m[1];
}
