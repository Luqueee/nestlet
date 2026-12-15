// Runs the Tinfra CLI of the linked checkout (`tinfra` in package.json points at it): the
// `tinfra` launcher would fetch `@tinfra/cli` from the registry, where no matching release exists.
import { spawnSync } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const tinfra = realpathSync(join(root, 'node_modules/tinfra'));
const cli = join(tinfra, '../cli/dist/commands/bin.js');
const result = spawnSync(process.execPath, [cli, ...process.argv.slice(2)], {
  cwd: root,
  stdio: 'inherit',
});
process.exitCode = result.status ?? 1;
