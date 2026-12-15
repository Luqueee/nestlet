import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/** @param {string} relative */
const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const protoc = process.env.PROTOC ?? 'protoc';
const version = execFileSync(protoc, ['--version'], { encoding: 'utf8' }).trim();
if (version !== 'libprotoc 36.2') throw new Error(`Expected protoc 36.2, got ${version}`);
const api = path('../../../api/');
const output = path('../src/generated/');
mkdirSync(output, { recursive: true });
const files = readdirSync(`${api}nestlet/v1/`)
  .filter((f) => f.endsWith('.proto'))
  .toSorted();
execFileSync(
  protoc,
  [
    `--plugin=protoc-gen-es=${path('../node_modules/.bin/protoc-gen-es')}`,
    `--proto_path=${api}nestlet/v1/`,
    `--proto_path=${api}`,
    `--es_out=${output}`,
    '--es_opt=target=ts,import_extension=none',
    ...files,
    // The `google.rpc` details of a failed call.
    'google/api/field_info.proto',
    'google/rpc/status.proto',
    'google/rpc/error_details.proto',
    'nestlet/method.proto',
    'nestlet/options.proto',
  ],
  { stdio: 'inherit' },
);
// machines.proto only declares the service; the SDK and its tests read the whole package from
// `machines_pb`, as before the messages moved to domain files.
for (const file of files.filter((f) => f !== 'machines.proto' && f !== 'workspaces.proto')) {
  appendFileSync(
    `${output}machines_pb.ts`,
    `export * from './${file.replace('.proto', '_pb')}';\n`,
  );
}
execFileSync(process.execPath, [path('../node_modules/tsdown/dist/run.mjs')], {
  cwd: path('../'),
  stdio: 'inherit',
});
