// The value language of the scenarios (api/conformance/README.md): how `$var`, `$unique`, `$bytes`
// and the other forms of args and expectations resolve, and how a result is matched.
import { randomBytes } from 'node:crypto';
import { mkdirSync, mkdtempSync, symlinkSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const fixturesDir = fileURLToPath(
  new URL('../../../../api/conformance/fixtures/', import.meta.url),
);

/**
 * What a scenario's steps share: the names they captured, a scratch directory, the values the
 * host's environment provides, and the capabilities the host reported.
 * @typedef {{
 *   vars: Map<string, unknown>,
 *   unique: Map<string, string>,
 *   scratch: string,
 *   fixtures: Record<string, string | undefined>,
 *   connect: () => import('../../dist/index.js').NestletClient,
 *   restart: () => Promise<void>,
 * }} Context
 */

/** The result of a call as the JSON the scenarios describe: no handles, bigints or dates. @param {unknown} value @returns {any} */
export function plain(value) {
  if (typeof value === 'bigint')
    return value <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(value) : value.toString();
  if (value instanceof Uint8Array) return value;
  if (value instanceof Date) return value.toISOString();
  if (Array.isArray(value)) return value.map(plain);
  if (value === null || typeof value !== 'object') return value;
  const record = /** @type {Record<string, unknown>} */ (value);
  const keys =
    typeof record.refresh === 'function'
      ? ['id', 'name', 'state', 'mounts', 'ip', 'network', 'forward', 'imageDigest', 'restored']
      : Object.keys(record);
  const entries = keys.map((key) => [key, record[key]]).filter(([, item]) => item !== undefined);
  return Object.fromEntries(entries.map(([key, item]) => [key, plain(item)]));
}

/** @param {unknown} value @param {string} path @returns {unknown} */
export function pick(value, path) {
  let node = value;
  for (const key of path === '.' || path === '' ? [] : path.split('.')) {
    if (node === null || node === undefined) return undefined;
    node = /** @type {any} */ (node)[key];
  }
  return node;
}

/** @param {unknown} value @returns {value is Record<string, unknown>} */
const isRecord = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);

/** @param {unknown} left @param {unknown} right */
const sameBytes = (left, right) =>
  left instanceof Uint8Array && right instanceof Uint8Array && Buffer.compare(left, right) === 0;

/** @param {unknown} left @param {unknown} right */
const sameList = (left, right) =>
  Array.isArray(left) &&
  Array.isArray(right) &&
  left.length === right.length &&
  left.every((item, i) => same(item, right[i]));

/** @param {unknown} left @param {unknown} right */
const sameRecord = (left, right) =>
  isRecord(left) &&
  isRecord(right) &&
  Object.keys(left).length === Object.keys(right).length &&
  Object.keys(left).every((key) => same(left[key], right[key]));

/** Deep equality of results: bytes by content, objects by their keys. @param {unknown} left @param {unknown} right @returns {boolean} */
export function same(left, right) {
  if (left instanceof Uint8Array || right instanceof Uint8Array) return sameBytes(left, right);
  if (Array.isArray(left) || Array.isArray(right)) return sameList(left, right);
  if (isRecord(left) || isRecord(right)) return sameRecord(left, right);
  return left === right;
}

/** `$bytes`: byte i is i modulo 256. @param {number} length */
const counting = (length) => Uint8Array.from({ length }, (_, i) => i % 256);

/** @param {Record<string, unknown>} tree @param {string} directory */
function writeTree(tree, directory) {
  for (const [path, entry] of Object.entries(tree)) {
    const file = join(directory, path);
    mkdirSync(dirname(file), { recursive: true });
    if (typeof entry === 'string') writeFileSync(file, entry);
    else symlinkSync(/** @type {{ link: string }} */ (entry).link, file);
  }
}

/** @type {Record<string, (arg: any, context: Context) => unknown>} */
const forms = {
  $var: (path, { vars }) => {
    const [root = '', ...rest] = String(path).split('.');
    if (!vars.has(root)) throw new Error(`$var ${root} was never captured`);
    const found = pick(vars.get(root), rest.join('.'));
    return typeof found === 'bigint' ? plain(found) : found;
  },
  $fixture: (name, { fixtures }) => {
    const value = fixtures[name];
    if (value === undefined) throw new Error(`fixture ${name} is not provided`);
    return value;
  },
  $file: (path) => join(fixturesDir, path),
  $scratch: (name, { scratch }) => join(scratch, name),
  $unique: (prefix, { unique }) => {
    if (!unique.has(prefix)) unique.set(prefix, `${prefix}-${randomBytes(4).toString('hex')}`);
    return unique.get(prefix);
  },
  $bytes: ({ length }) => counting(length),
  $tree: (tree, { scratch }) => {
    const directory = mkdtempSync(join(scratch, 'tree-'));
    writeTree(tree, directory);
    return directory;
  },
};

/** @param {unknown} value @returns {value is Record<string, unknown>} */
const isForm = (value) => {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false;
  const keys = Object.keys(value);
  return (
    keys.length === 1 && (keys[0] === '$add' || keys[0] === '$var' || (keys[0] ?? '') in forms)
  );
};

/** Resolves the value forms inside `value`. @param {unknown} value @param {Context} context @returns {any} */
export function resolve(value, context) {
  if (Array.isArray(value)) return value.map((item) => resolve(item, context));
  if (value === null || typeof value !== 'object') return value;
  if (isForm(value)) {
    const [[key, arg] = ['', undefined]] = Object.entries(value);
    if (key === '$add')
      return /** @type {unknown[]} */ (arg).reduce(
        (sum, item) => Number(sum) + Number(resolve(item, context)),
        0,
      );
    return /** @type {Function} */ (forms[key])(
      key === '$var' ? arg : resolve(arg, context),
      context,
    );
  }
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [key, resolve(item, context)]),
  );
}

/** @type {Record<string, (actual: any, arg: any) => boolean>} */
const operators = {
  $ne: (actual, arg) => !same(actual, arg),
  $gt: (actual, arg) => Number(actual) > arg,
  $length: (actual, arg) => actual?.length === arg,
  $matches: (actual, arg) => {
    const text = actual instanceof Uint8Array ? new TextDecoder().decode(actual) : actual;
    return typeof text === 'string' && new RegExp(arg).test(text);
  },
  $text: (actual, arg) =>
    (actual instanceof Uint8Array ? new TextDecoder().decode(actual) : actual) === arg,
  $exists: (actual, arg) => (actual !== undefined) === arg,
};

/**
 * Why `actual` does not meet `matcher`, or undefined when it does.
 * @param {unknown} actual @param {unknown} matcher @param {Context} context
 */
export function mismatch(actual, matcher, context) {
  const keys = matcher && typeof matcher === 'object' ? Object.keys(matcher) : [];
  const operator = keys.length === 1 ? operators[keys[0] ?? ''] : undefined;
  if (operator) {
    const arg = resolve(/** @type {any} */ (matcher)[keys[0] ?? ''], context);
    return operator(actual, arg) ? undefined : `${shown(actual)} fails ${keys[0]} ${shown(arg)}`;
  }
  const wanted = resolve(matcher, context);
  return same(actual, wanted) ? undefined : `${shown(actual)} is not ${shown(wanted)}`;
}

/** @param {unknown} value */
const shown = (value) =>
  value instanceof Uint8Array
    ? `${value.length} bytes "${new TextDecoder().decode(value.subarray(0, 60))}"`
    : JSON.stringify(value);

/** The mismatches of a result against an `expect` object (result path to matcher). @param {unknown} result @param {Record<string, unknown>} expect @param {Context} context @returns {string[]} */
export function mismatches(result, expect, context) {
  const found = [];
  for (const [path, matcher] of Object.entries(expect)) {
    const why = mismatch(pick(result, path), matcher, context);
    if (why) found.push(`${path}: ${why}`);
  }
  return found;
}
