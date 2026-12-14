import { isAbsolute } from 'node:path';
import type { RegistryPolicy } from '../system-model.js';

const text = (value: unknown): value is string => typeof value === 'string' && value !== '';
const absolute = (value: unknown): value is string =>
  text(value) && isAbsolute(value) && !value.includes('\0');
const optional = (value: unknown, ok: (value: unknown) => boolean) =>
  value === undefined || ok(value);

function validOptions(
  options: Record<'endpoint' | 'insecureHttp' | 'caFile' | 'tokenHosts', unknown>,
) {
  const { endpoint, insecureHttp, caFile, tokenHosts } = options;
  return (
    optional(endpoint, text) &&
    optional(insecureHttp, (v) => typeof v === 'boolean') &&
    optional(caFile, absolute) &&
    optional(tokenHosts, (v) => Array.isArray(v) && v.every(text))
  );
}

function validRegistry(registry: unknown): boolean {
  if (!registry || typeof registry !== 'object') return false;
  const { name, username, passwordFile, endpoint, insecureHttp, caFile, tokenHosts, ...rest } =
    registry as Partial<RegistryPolicy>;
  return (
    Object.keys(rest).length === 0 &&
    text(name) &&
    validOptions({ endpoint, insecureHttp, caFile, tokenHosts }) &&
    optional(username, text) &&
    optional(passwordFile, absolute) &&
    // Credentials are a pair: the host reads the password from its own file.
    (username === undefined) === (passwordFile === undefined)
  );
}

/** The `system.registries` policy: unique non-empty names and absolute paths, shape only. */
export function validRegistries(registries: unknown): boolean {
  return (
    registries === undefined ||
    (Array.isArray(registries) &&
      registries.every(validRegistry) &&
      new Set(registries.map((registry: RegistryPolicy) => registry.name)).size ===
        registries.length)
  );
}
