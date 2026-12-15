import { MachineConfigError } from './errors.js';

export const block = 512;
/** The end of an archive: two zero blocks. */
export const end = Buffer.alloc(2 * block);

export interface Entry {
  /** Relative, with `/` separators and no trailing slash. */
  readonly name: string;
  readonly type: 'file' | 'directory' | 'symlink';
  /** Permission bits, at most 0o7777. */
  readonly mode: number;
  readonly size: number;
  readonly link?: string;
}

const tooLong = (name: string) => new MachineConfigError('context', `path is too long: ${name}`);

/** The ustar `name` and `prefix` fields for `path`, splitting at a `/` when it is over 100 bytes. */
function split(path: string): [string, string] {
  if (Buffer.byteLength(path) <= 100) return [path, ''];
  for (let i = path.indexOf('/'); i !== -1; i = path.indexOf('/', i + 1)) {
    const prefix = path.slice(0, i);
    const name = path.slice(i + 1);
    if (Buffer.byteLength(prefix) <= 155 && Buffer.byteLength(name) <= 100) return [name, prefix];
  }
  throw tooLong(path);
}

function put(into: Buffer, at: number, length: number, text: string): void {
  if (into.write(text, at, length, 'utf8') !== Buffer.byteLength(text)) throw tooLong(text);
}

function octal(into: Buffer, at: number, length: number, value: number): void {
  if (value >= 8 ** (length - 1)) throw new MachineConfigError('context', 'a file is too large');
  put(into, at, length, `${value.toString(8).padStart(length - 1, '0')}\0`);
}

/** One ustar header: owner 0:0, mtime 0, so equal contexts give equal archives. */
export function header({ name, type, mode, size, link = '' }: Entry): Buffer {
  const out = Buffer.alloc(block);
  const [short, prefix] = split(type === 'directory' ? `${name}/` : name);
  put(out, 0, 100, short);
  octal(out, 100, 8, mode);
  octal(out, 108, 8, 0);
  octal(out, 116, 8, 0);
  octal(out, 124, 12, type === 'file' ? size : 0);
  octal(out, 136, 12, 0);
  out.fill(0x20, 148, 156);
  out.write(type === 'file' ? '0' : type === 'directory' ? '5' : '2', 156, 'latin1');
  put(out, 157, 100, link);
  out.write('ustar\u000000', 257, 'latin1');
  put(out, 345, 155, prefix);
  let sum = 0;
  for (const byte of out) sum += byte;
  put(out, 148, 8, `${sum.toString(8).padStart(6, '0')}\0 `);
  return out;
}

/** Zero bytes that pad `size` bytes of data to whole blocks. */
export const padding = (size: number): number => (block - (size % block)) % block;
