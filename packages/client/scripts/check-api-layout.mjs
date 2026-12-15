// Fails when a file of the API description (api/) has more than 250 non-blank lines: one subject
// per file, small enough to review.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const ceiling = 250;

/** @param {string} directory @returns {string[]} the files over the ceiling, with their length */
export function oversized(directory) {
  /** @type {string[]} */
  const found = [];
  for (const entry of readdirSync(directory, { withFileTypes: true, recursive: true })) {
    if (!entry.isFile() || !entry.name.endsWith('.proto')) continue;
    const file = join(entry.parentPath, entry.name);
    const lines = readFileSync(file, 'utf8')
      .split('\n')
      .filter((line) => line.trim() !== '').length;
    if (lines > ceiling) found.push(`${file}: ${lines} non-blank lines, over ${ceiling}`);
  }
  return found;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const found = oversized(fileURLToPath(new URL('../../../api/', import.meta.url)));
  for (const line of found) console.error(line);
  process.exitCode = found.length > 0 ? 1 : 0;
}
