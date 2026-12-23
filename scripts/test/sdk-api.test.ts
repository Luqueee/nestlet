// `release:check-sdk` must demand a minor bump for an incompatible API change, and only that.
import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { root } from '../lib/root';
import { atLeast, diffSurface, highestTag, minimumVersion, parseGorelease, pythonReport, readSurface, worst } from '../release/sdk-api-lib';

test('the base is the highest released version, compared numerically', () => {
  const tags = ['sdks/go/v0.4.1', 'sdks/go/v0.10.0', 'sdks/go/v0.9.2', 'sdks/go/v0.11.0-rc.1', 'sdks/typescript/v9.0.0', 'v1.0.0'];
  expect(highestTag(tags, 'sdks/go/v')).toBe('0.10.0');
  expect(highestTag(['v1.0.0'], 'sdks/go/v')).toBeUndefined();
});

test('an incompatible change moves the breaking digit, anything else only needs a greater version', () => {
  expect(minimumVersion('0.4.1', 'incompatible')).toBe('0.5.0');
  expect(minimumVersion('1.4.1', 'incompatible')).toBe('2.0.0');
  expect(minimumVersion('0.4.1', 'compatible')).toBe('0.4.2');
  expect(minimumVersion('0.4.1', 'none')).toBe('0.4.2');
  expect(atLeast('0.5.0', '0.5.0')).toBe(true);
  expect(atLeast('0.10.0', '0.5.0')).toBe(true);
  expect(atLeast('0.4.9', '0.5.0')).toBe(false);
  expect(atLeast('1.0.0', '0.5.0')).toBe(true);
  expect(worst(['none', 'incompatible', 'compatible'])).toBe('incompatible');
  expect(worst([])).toBe('none');
});

test('gorelease output becomes a verdict with its concrete changes', () => {
  const summary = '# summary\nv0.4.2 is a valid semantic version for this release.\n';
  expect(parseGorelease(summary)).toEqual({ verdict: 'none', changes: [] });
  const added = '# example.com/m/src\n## compatible changes\nNewThing: added\n\n' + summary;
  expect(parseGorelease(added)).toEqual({ verdict: 'compatible', changes: ['example.com/m/src: NewThing: added'] });
  const broken = '# example.com/m/src\n## incompatible changes\nDial: removed\n## compatible changes\nNew: added\n\n' + summary;
  expect(parseGorelease(broken)).toEqual({ verdict: 'incompatible', changes: ['example.com/m/src: Dial: removed'] });
});

test('the surface diff: additions are compatible, removals and changes are not', () => {
  const base = new Map([['.:a', 'function a(): void'], ['.:b', 'type b = 1']]);
  expect(diffSurface(base, new Map(base))).toEqual({ verdict: 'none', changes: [] });
  expect(diffSurface(base, new Map([...base, ['.:c', 'type c = 2']]))).toEqual({ verdict: 'compatible', changes: ['.:c: added'] });
  expect(diffSurface(base, new Map([['.:a', 'function a(): void']])).changes).toEqual(['.:b: removed']);
  expect(diffSurface(base, new Map([['.:a', 'function a(x: number): void'], ['.:b', 'type b = 1']])).changes).toEqual(['.:a: declaration changed']);
});

test.skipIf(!Bun.which('uv'))('the Python report names a removed function, not an added one, and accepts a base without the package', async () => {
  const repo = mkdtempSync(`${tmpdir()}/python-api.`);
  const git = (...args: string[]) =>
    expect(Bun.spawnSync(['git', '-c', 'user.name=t', '-c', 'user.email=t@t', '-c', 'commit.gpgsign=false', '-c', 'core.hooksPath=/dev/null', ...args], { cwd: repo }).exitCode).toBe(0);
  const source = (text: string) => writeFileSync(`${repo}/sdks/python/src/nestlet/__init__.py`, text);
  const two = 'def connect() -> None: ...\n\n\ndef resume() -> None: ...\n';
  try {
    git('init', '--quiet');
    git('commit', '--quiet', '--allow-empty', '-m', 'without the package');
    git('tag', 'none');
    mkdirSync(`${repo}/sdks/python/src/nestlet`, { recursive: true });
    source(two);
    git('add', '.');
    git('commit', '--quiet', '-m', 'with the package');
    git('tag', 'base');
    source(`${two}\n\ndef added() -> None: ...\n`);
    expect(await pythonReport(repo, 'base')).toEqual({ verdict: 'none', changes: [] });
    source('def connect() -> None: ...\n');
    const removed = await pythonReport(repo, 'base');
    expect(removed.verdict).toBe('incompatible');
    expect(removed.changes.join()).toContain('resume');
    expect(await pythonReport(repo, 'none')).toEqual({ verdict: 'none', changes: [] });
    expect(pythonReport(repo, 'missing')).rejects.toThrow('git ls-tree');
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
}, 120_000);

// Needs the TypeScript the SDK is built with (`npm ci` in sdks/typescript).
const typescript = `${root}/sdks/typescript/package.json`;
const installed = await Bun.file(`${root}/sdks/typescript/node_modules/typescript/package.json`).exists();

test.skipIf(!installed)('the type surface ignores layout and comments and follows the types a declaration uses', () => {
  const dir = mkdtempSync(`${tmpdir()}/surface.`);
  try {
    const surface = (name: string, files: Record<string, string>) => {
      mkdirSync(`${dir}/${name}`);
      for (const [file, text] of Object.entries(files)) writeFileSync(`${dir}/${name}/${file}`, text);
      return readSurface(typescript, `${dir}/${name}`, { '.': './index.d.ts' });
    };
    const base = surface('base', {
      'index.d.ts': `export { Options } from './options.js';\nexport declare function run(o: Options): void;\nimport { Options } from './options.js';\nexport declare const keep: number;\n`,
      'options.d.ts': `export interface Options { a: string }\n`,
    });
    const same = surface('same', {
      'index.d.ts': `import { Options } from './options.js';\n// reordered, commented\nexport declare const keep: number;\nexport declare function run(\n  o: Options,\n): void;\nexport { Options } from './options.js';\n`,
      'options.d.ts': `/** doc */\nexport interface Options {\n  a: string;\n}\n`,
    });
    expect(diffSurface(base, same)).toEqual({ verdict: 'none', changes: [] });
    const changed = surface('changed', {
      'index.d.ts': `export { Options } from './options.js';\nimport { Options } from './options.js';\nexport declare function run(o: Options): void;\nexport declare const keep: number;\nexport declare const extra: number;\n`,
      'options.d.ts': `export interface Options { a: number }\n`,
    });
    const diff = diffSurface(base, changed);
    // `run` changed only through the type of its parameter.
    expect(diff.verdict).toBe('incompatible');
    expect(diff.changes.sort()).toEqual(['.:Options: declaration changed', '.:run: declaration changed']);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
