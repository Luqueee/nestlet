import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const generated = path.join(root, 'test', 'types', 'generated');
const heading = '## High-level entry point (`@nestlet/client/machines`)';

/** The ts code blocks of the entry point's README section. @param {string} readme */
export function examples(readme) {
  const start = readme.indexOf(heading);
  if (start < 0) throw new Error(`README has no section ${heading}`);
  const rest = readme.slice(start + heading.length);
  const end = rest.search(/^## /m);
  const section = end < 0 ? rest : rest.slice(0, end);
  return [...section.matchAll(/```ts\n([\s\S]*?)```/g)].map((match) => match[1] ?? '');
}

/** Type-checks the README examples and the type tests against the built package. */
function check() {
  const blocks = examples(readFileSync(path.join(root, 'README.md'), 'utf8'));
  if (blocks.length === 0) throw new Error('README entry point section has no ts examples');
  rmSync(generated, { recursive: true, force: true });
  mkdirSync(generated, { recursive: true });
  for (const [index, code] of blocks.entries())
    writeFileSync(path.join(generated, `readme-${index + 1}.ts`), code);
  execFileSync(
    process.execPath,
    [path.join(root, 'node_modules', 'typescript', 'bin', 'tsc'), '-p', 'tsconfig.types.json'],
    { cwd: root, stdio: 'inherit' },
  );
  console.log(`Type examples passed (${blocks.length} README examples)`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    check();
  } finally {
    rmSync(generated, { recursive: true, force: true });
  }
}
