// Rules of `release:check-sdk` without I/O (except the two readers of source code), so they are testable.
import { createRequire } from 'node:module';
import type * as TS from 'typescript';
import { root } from '../lib/root';
import { exec } from '../lib/run';
import { parseVersion } from './version';

export type Verdict = 'none' | 'compatible' | 'incompatible';
export interface Report {
  verdict: Verdict;
  changes: string[]; // the concrete incompatible changes, or else the compatible ones
}

/** Highest `X.Y.Z` among tags `<prefix>X.Y.Z`; other tags are ignored. */
export function highestTag(tags: string[], prefix: string): string | undefined {
  const versions = tags
    .filter((t) => t.startsWith(prefix) && /^\d+\.\d+\.\d+$/.test(t.slice(prefix.length)))
    .map((t) => t.slice(prefix.length));
  return versions.sort((a, b) => cmp(parseVersion(a), parseVersion(b))).at(-1);
}

const cmp = (a: number[], b: number[]) => {
  const i = a.findIndex((n, k) => n !== b[k]);
  return i === -1 ? 0 : a[i] - b[i];
};

/** Smallest version that may follow `base` given the verdict (SemVer 0.x: the minor is the breaking digit). */
export function minimumVersion(base: string, verdict: Verdict): string {
  const [major, minor, patch] = parseVersion(base);
  if (verdict !== 'incompatible') return `${major}.${minor}.${patch + 1}`;
  return major === 0 ? `0.${minor + 1}.0` : `${major + 1}.0.0`;
}

/** Whether `version` is at least `minimum` (both X.Y.Z). */
export const atLeast = (version: string, minimum: string) => cmp(parseVersion(version), parseVersion(minimum)) >= 0;

/** The worst verdict of several. */
export function worst(verdicts: Verdict[]): Verdict {
  const order: Verdict[] = ['none', 'compatible', 'incompatible'];
  return verdicts.reduce((a, b) => (order.indexOf(b) > order.indexOf(a) ? b : a), 'none');
}

/** gorelease's text: `## incompatible changes` and `## compatible changes` sections under `# <package>`. */
export function parseGorelease(text: string): Report {
  const found: Record<string, string[]> = { incompatible: [], compatible: [] };
  let pkg = '';
  let section: string[] | undefined;
  for (const line of text.split('\n')) {
    if (/^# summary/.test(line)) section = undefined;
    else if (line.startsWith('# ')) pkg = line.slice(2).trim();
    else if (/^## (incompatible|compatible) changes/.test(line)) section = found[line.slice(3).split(' ')[0]];
    else if (line.startsWith('#')) section = undefined;
    else if (section && line.trim()) section.push(`${pkg}: ${line.trim()}`);
  }
  if (found.incompatible.length) return { verdict: 'incompatible', changes: found.incompatible };
  if (found.compatible.length) return { verdict: 'compatible', changes: found.compatible };
  return { verdict: 'none', changes: [] };
}

/**
 * What griffe finds incompatible in `sdks/python` of the repository `repo` since `ref`. It does not
 * report additions. A base without the package has nothing to compare. Needs uv.
 */
export async function pythonReport(repo: string, ref: string): Promise<Report> {
  const run = (cmd: string[]) => exec(cmd, { cwd: repo, stdout: 'pipe', stderr: 'pipe' });
  const base = await run(['git', 'ls-tree', '--name-only', ref, 'sdks/python/src/nestlet']);
  if (base.status) throw new Error(`git ls-tree failed:\n${base.stderr}`);
  if (!base.stdout) return { verdict: 'none', changes: [] };
  const { status, stdout, stderr } = await run([
    'uv', 'run', '--project', `${root}/sdks/python`, '--locked', '--quiet',
    'griffe', 'check', 'nestlet', '--against', ref, '--search', 'sdks/python/src', '--format', 'oneline',
  ]);
  if (!status) return { verdict: 'none', changes: [] };
  const changes = `${stdout}\n${stderr}`.split('\n').filter((line) => /^\S+:\d+: /.test(line));
  if (!changes.length) throw new Error(`griffe failed:\n${stdout}${stderr}`);
  return { verdict: 'incompatible', changes };
}

/** exported name -> normalized declaration text; the conservative rule of the TypeScript SDK. */
export type Surface = Map<string, string>;

export function diffSurface(base: Surface, next: Surface): Report {
  const incompatible = [...base].flatMap(([name, text]) =>
    !next.has(name) ? [`${name}: removed`] : next.get(name) !== text ? [`${name}: declaration changed`] : [],
  );
  if (incompatible.length) return { verdict: 'incompatible', changes: incompatible };
  const added = [...next.keys()].filter((name) => !base.has(name)).map((name) => `${name}: added`);
  return { verdict: added.length ? 'compatible' : 'none', changes: added };
}

/**
 * The public type surface of a built package: every export of each entry `.d.ts`, keyed `<entry>:<name>`.
 * A declaration is its printed text without comments, `export`/`declare`, plus (transitively) the
 * top-level declarations of the package it mentions, so a changed parameter type changes its users.
 * Types of other packages are not followed. `ts` is the TypeScript the SDK is built with.
 */
export function readSurface(typescript: string, packageDir: string, entries: Record<string, string>): Surface {
  const ts = createRequire(typescript)('typescript') as typeof TS;
  const files = Object.entries(entries).map(([entry, file]) => [entry, `${packageDir}/${file.replace(/^\.\//, '')}`]);
  const program = ts.createProgram(
    files.map(([, file]) => file),
    {
      moduleResolution: ts.ModuleResolutionKind.Bundler,
      module: ts.ModuleKind.ESNext,
      target: ts.ScriptTarget.ESNext,
      skipLibCheck: true,
      types: [],
    },
  );
  const checker = program.getTypeChecker();
  const printer = ts.createPrinter({ removeComments: true });
  const local = (symbol: TS.Symbol) =>
    symbol.declarations?.length &&
    symbol.declarations.every((d) => d.getSourceFile().fileName.startsWith(`${packageDir}/`) && !d.getSourceFile().fileName.includes('/node_modules/'));
  const resolve = (symbol: TS.Symbol) =>
    symbol.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(symbol) : symbol;
  const text = (d: TS.Declaration) =>
    printer
      .printNode(ts.EmitHint.Unspecified, d, d.getSourceFile())
      .replace(/^(export\s+|declare\s+|default\s+)+/, '')
      .replace(/\s+/g, ' ');

  const surface: Surface = new Map();
  for (const [entry, file] of files) {
    const sourceFile = program.getSourceFile(file);
    const module = sourceFile && checker.getSymbolAtLocation(sourceFile);
    if (!module) throw new Error(`${file} is not a module`);
    for (const exported of checker.getExportsOfModule(module)) {
      const closure = new Map<string, string>();
      const visit = (symbol: TS.Symbol) => {
        const declarations = symbol.declarations ?? [];
        const key = `${symbol.name}=${declarations.map(text).sort().join(' | ')}`;
        if (closure.has(key)) return;
        closure.set(key, '');
        for (const d of declarations)
          (function walk(node: TS.Node) {
            if (ts.isIdentifier(node)) {
              const found = checker.getSymbolAtLocation(node);
              const target = found && resolve(found);
              if (target && local(target) && target.declarations!.every((x) => ts.isSourceFile(x.parent) || ts.isModuleBlock(x.parent)))
                visit(target);
            }
            ts.forEachChild(node, walk);
          })(d);
      };
      visit(resolve(exported));
      surface.set(`${entry}:${exported.name}`, [...closure.keys()].sort().join('\n'));
    }
  }
  return surface;
}
