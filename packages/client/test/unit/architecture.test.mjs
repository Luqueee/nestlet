import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { validate } from '../../scripts/architecture.mjs';

const client = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

/** @param {import('node:test').TestContext} t */
function fixture(t) {
  const root = mkdtempSync(path.join(client, '.architecture-test-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, 'src', 'generated'), { recursive: true });
  /** @param {string} file @param {string} text */
  const write = (file, text) => writeFileSync(path.join(root, file), text);
  /** @type {Record<string, string[]>} */
  const policy = {
    'src/index.ts': ['src/model.ts'],
    'src/model.ts': [],
    'src/generated/wire.ts': [],
  };
  const save = () => write('architecture.json', JSON.stringify(policy));
  write(
    'package.json',
    JSON.stringify({
      type: 'module',
      exports: { '.': { types: './dist/index.d.ts', import: './dist/index.js' } },
    }),
  );
  write(
    'tsconfig.json',
    JSON.stringify({
      compilerOptions: {
        module: 'NodeNext',
        target: 'ES2023',
        rootDir: 'src',
        outDir: 'dist',
        types: [],
        strict: true,
      },
    }),
  );
  write('tsconfig.build.json', JSON.stringify({ extends: './tsconfig.json' }));
  write('src/index.ts', "export type { Model } from './model.js';\n");
  write('src/model.ts', 'export interface Model { value: string }\n');
  write('src/generated/wire.ts', 'export interface Wire { value: string }\n');
  save();
  return { root, write, policy, save };
}

await test('accepts registered acyclic modules and a clean public declaration graph', (t) => {
  const { root } = fixture(t);
  assert.deepEqual(validate(root), []);
});

await test('rejects unregistered sources and nonliteral dynamic imports', (t) => {
  const { root, write } = fixture(t);
  write('src/extra.ts', 'export {}');
  write('src/model.ts', 'const name = "x"; void import(name); export interface Model {}');
  const findings = validate(root);
  assert.ok(findings.some((finding) => finding.includes('unregistered source src/extra.ts')));
  assert.ok(findings.some((finding) => finding.includes('nonliteral module specifier')));
});

await test('rejects forbidden type and dynamic edges, and cycles even when edges are allowed', (t) => {
  const { root, write, policy, save } = fixture(t);
  write(
    'src/model.ts',
    "import type { Wire } from './generated/wire.js'; void import('./index.js'); export interface Model { wire: Wire }",
  );
  let findings = validate(root);
  assert.ok(
    findings.some((finding) =>
      finding.includes('dependency: src/model.ts -> src/generated/wire.ts'),
    ),
  );
  assert.ok(
    findings.some((finding) => finding.includes('dependency: src/model.ts -> src/index.ts')),
  );
  policy['src/model.ts'] = ['src/generated/wire.ts', 'src/index.ts'];
  save();
  findings = validate(root);
  assert.ok(findings.some((finding) => finding.startsWith('cycle:')));
  assert.ok(findings.some((finding) => finding.startsWith('public-type:')));
});

await test('rejects source escapes, extra package exports and transitive external wire types', (t) => {
  const { root, write, policy, save } = fixture(t);
  write(
    'package.json',
    JSON.stringify({
      type: 'module',
      exports: {
        '.': { types: './dist/index.d.ts', import: './dist/index.js' },
        './extra': './dist/model.js',
      },
    }),
  );
  write(
    'src/model.ts',
    "import type { Message } from '@bufbuild/protobuf'; import('../outside.js'); export type Model = Message<'wire'>;",
  );
  policy['src/model.ts'] = ['@bufbuild/protobuf'];
  save();
  const findings = validate(root);
  assert.ok(findings.some((finding) => finding.startsWith('public-entry:')));
  assert.ok(findings.some((finding) => finding.includes('dependency: src/model.ts -> outside.ts')));
  // The missing outside module prevents declaration analysis rather than silently passing.
  assert.ok(findings.some((finding) => finding.startsWith('analysis:')));
  write(
    'src/model.ts',
    "import type { Message } from '@bufbuild/protobuf'; export type Model = Message<'wire'>;",
  );
  assert.ok(validate(root).some((finding) => finding.includes('public-type: @bufbuild/protobuf')));
});

await test('rejects Effect in public declarations even when its internal import is allowed', (t) => {
  const { root, write, policy, save } = fixture(t);
  write(
    'src/model.ts',
    "import type { Effect } from 'effect'; export type Model = Effect.Effect<string>;",
  );
  policy['src/model.ts'] = ['effect'];
  save();
  assert.ok(validate(root).some((finding) => finding.includes('public-type: effect')));
});
