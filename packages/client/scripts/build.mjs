import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** @param {string} relative */
const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const protoc = process.env.PROTOC ?? 'protoc';
const version = execFileSync(protoc, ['--version'], { encoding: 'utf8' }).trim();
if (version !== 'libprotoc 36.2') throw new Error(`Expected protoc 36.2, got ${version}`);
const proto = path('../../../crates/nestlet-runtime/proto/');
const output = path('../src/generated/');
mkdirSync(output, { recursive: true });
execFileSync(
  protoc,
  [
    `--plugin=protoc-gen-es=${path('../node_modules/.bin/protoc-gen-es')}`,
    `--proto_path=${proto}`,
    `--es_out=${output}`,
    '--es_opt=target=ts,import_extension=js',
    'workspaces.proto',
    'machines.proto',
  ],
  { stdio: 'inherit' },
);
rmSync(path('../dist'), { recursive: true, force: true });
execFileSync(
  process.execPath,
  [path('../node_modules/typescript/bin/tsc'), '-p', path('../tsconfig.build.json')],
  { stdio: 'inherit' },
);
