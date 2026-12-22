// Fails when a rule decision of the API checks has no written reason: an entry of
// `except`, `ignore`, `ignore_only` or `excludes` in buf.yaml, a top-level entry of
// api-linter.yaml, or an in-proto `(-- api-linter: ... --)` directive without
// `aip.dev/not-precedent:` text. A reason is a comment on the line above the entry
// (or after it on the same line). Usage: bun check/reasons.ts [root]
import { root as repoRoot } from '../lib/root';

const hasReason = (prev: string, line: string) =>
  /^ *#[ ]*[^ ]/.test(prev) || /[ ]#[ ]*[^ ]/.test(line);
const indent = (s: string) => s.length - s.trimStart().length;

// `buf`: entries inside the rule lists; `linter`: every `- ` at column 0.
async function yamlEntries(
  file: string,
  mode: 'buf' | 'linter',
  problems: string[],
): Promise<void> {
  if (!(await Bun.file(file).exists())) return void problems.push(`${file}: missing`);
  let prev = '';
  let section = '';
  let sectionIndent = 0;
  (await Bun.file(file).text())
    .replace(/\n$/, '')
    .split('\n')
    .forEach((line, n) => {
      if (/^ *(#.*)?$/.test(line)) return void (prev = line);
      const i = indent(line);
      const report = () =>
        problems.push(`${file}:${n + 1}: entry without a reason comment: ${line}`);
      if (mode === 'linter') {
        if (line.startsWith('- ') && !hasReason(prev, line)) report();
      } else {
        if (section && i <= sectionIndent) section = '';
        const heading = line.match(/^ *(except|ignore|ignore_only|excludes):[ ]*$/);
        if (heading) {
          section = heading[1];
          sectionIndent = i;
        } else if (
          section === 'ignore_only'
            ? i === sectionIndent + 2 && /:[ ]*$/.test(line)
            : section && /^ *- /.test(line)
        ) {
          if (!hasReason(prev, line)) report();
        }
      }
      prev = line;
    });
}

// Returns one message per unexplained decision; empty when the tree passes.
export async function checkReasons(root: string): Promise<string[]> {
  const problems: string[] = [];
  await yamlEntries(`${root}/buf.yaml`, 'buf', problems);
  await yamlEntries(`${root}/api-linter.yaml`, 'linter', problems);
  for (const rel of [...new Bun.Glob('**/*.proto').scanSync(`${root}/api`)].sort()) {
    const path = `${root}/api/${rel}`;
    const text = await Bun.file(path).text();
    for (const m of text.matchAll(/\(--\s*api-linter:([\s\S]*?)--\)/g)) {
      if (/aip\.dev\/not-precedent:\s*\S/.test(m[1])) continue;
      const line = 1 + (text.slice(0, m.index).match(/\n/g)?.length ?? 0);
      problems.push(
        `${path}:${line}: in-proto api-linter directive without \`aip.dev/not-precedent:\` reason`,
      );
    }
  }
  return problems;
}

if (import.meta.main) {
  const problems = await checkReasons(Bun.argv[2] ?? repoRoot);
  for (const p of problems) console.log(p);
  process.exit(problems.length ? 1 : 0);
}
