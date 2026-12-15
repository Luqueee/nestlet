import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** @param {string} relative */
const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const protoc = process.env.PROTOC ?? 'protoc';
const version = execFileSync(protoc, ['--version'], { encoding: 'utf8' }).trim();
if (version !== 'libprotoc 36.2') throw new Error(`Expected protoc 36.2, got ${version}`);
const api = path('../../../api/');
const output = path('../src/generated/');
mkdirSync(output, { recursive: true });
execFileSync(
  protoc,
  [
    `--plugin=protoc-gen-es=${path('../node_modules/.bin/protoc-gen-es')}`,
    `--proto_path=${api}nestlet/v1/`,
    `--proto_path=${api}`,
    `--es_out=${output}`,
    '--es_opt=target=ts,import_extension=none',
    'workspaces.proto',
    'machines.proto',
    'nestlet/options.proto',
  ],
  { stdio: 'inherit' },
);
execFileSync(process.execPath, [path('../node_modules/tsdown/dist/run.mjs')], {
  cwd: path('../'),
  stdio: 'inherit',
});
