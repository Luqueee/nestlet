// Real-guest rig run: `bun run test:rig [RIG OPTIONS...]`; every argument goes to the rig unchanged.
import { root } from '../lib/root';
import { exec, onInterrupt } from '../lib/run';

process.chdir(root);
onInterrupt(() => 'Interrupted');
const { status } = await exec([
  'cargo',
  'run',
  '--release',
  '--locked',
  '-p',
  'nestlet-rig',
  '--',
  'run',
  ...Bun.argv.slice(2),
]);
process.exit(status);
