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
