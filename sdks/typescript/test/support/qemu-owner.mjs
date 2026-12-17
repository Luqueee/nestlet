// Which QEMU processes belong to a test. A host passes its environment to the QEMU it starts, and
// that environment is fixed at exec, so a variable set by the test names the VMs of its hosts even
// after a host died and left them orphaned. Counting by this tag keeps the detection of a QEMU that
// outlived its host, and neither sees the VMs of another test file running in parallel nor of other
// users of the machine. Nothing here signals a process.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

/** The variable a test sets in its own process, and a host service in its environment, to tag the VMs. */
export const ownerVariable = 'NESTLET_TEST_OWNER';

/** @param {unknown} error */
const codeOf = (error) => (error instanceof Error && 'code' in error ? error.code : undefined);

/** @param {string} path @returns {string | undefined} undefined: the process is gone */
function readIfPresent(path) {
  try {
    return readFileSync(path, 'latin1');
  } catch (error) {
    if (codeOf(error) === 'ENOENT' || codeOf(error) === 'ESRCH') return undefined;
    throw error;
  }
}

/** The owner tag in a process's raw environment, if it has one. @param {string} environ */
function ownerIn(environ) {
  const prefix = `${ownerVariable}=`;
  const entry = environ.split('\0').find((item) => item.startsWith(prefix));
  return entry?.slice(prefix.length);
}

/** @param {string} path @returns {number | undefined} */
function uidOf(path) {
  try {
    return statSync(path).uid;
  } catch {
    return undefined;
  }
}

/**
 * The owner tag of QEMU process `entry`, `undefined` when it has none or is gone. An unreadable
 * environment of a process of this user throws: it may be ours, so it is not counted as absent. One
 * of another user cannot be ours and has no tag here.
 * @param {string} dir @param {string} entry
 */
function ownerOf(dir, entry) {
  try {
    const environ = readIfPresent(join(dir, 'environ'));
    return environ === undefined ? undefined : ownerIn(environ);
  } catch (error) {
    if (uidOf(dir) !== process.getuid?.()) return undefined; // gone, or not ours
    throw new Error(
      `cannot read the environment of QEMU process ${entry}, so whether it is this test's is unknown: ${error instanceof Error ? error.message : String(error)}`,
      { cause: error },
    );
  }
}

/**
 * The QEMU processes whose environment carries one of `tags`.
 * @param {Iterable<string>} tags
 * @param {{ procRoot?: string }} [options]
 */
export function countOwnedQemus(tags, { procRoot = '/proc' } = {}) {
  const wanted = new Set(tags);
  let count = 0;
  for (const entry of readdirSync(procRoot)) {
    const dir = join(procRoot, entry);
    // As `pgrep qemu-system` matches: the process name, which the kernel truncates to 15 bytes.
    if (!/^\d+$/.test(entry) || !readIfPresent(join(dir, 'comm'))?.startsWith('qemu-system'))
      continue;
    const owner = ownerOf(dir, entry);
    if (owner !== undefined && wanted.has(owner)) count++;
  }
  return count;
}
