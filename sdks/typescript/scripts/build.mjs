import { execFileSync } from 'node:child_process';
import {
  appendFileSync,
  cpSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

/** @param {string} relative */
const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const api = path('../../../api/');
const repository = path('../../../');
const output = path('../src/generated/');
const packages = ['machines', 'host'].map((p) => `nestlet/${p}/v1/`);
const files = packages.flatMap((dir) =>
  readdirSync(`${api}${dir}`)
    .filter((f) => f.endsWith('.proto'))
    .toSorted()
    .map((f) => `${dir}${f}`),
);
const scratch = mkdtempSync(`${tmpdir()}/nestlet-buf-`);
try {
  execFileSync(
    'buf',
    [
      'generate',
      '--template',
      'buf.gen.ts.yaml',
      '--output',
      scratch,
      ...[
        'nestlet/machines/v1',
        'nestlet/host/v1',
        'google/api/field_info.proto',
        'google/rpc/status.proto',
        'google/rpc/error_details.proto',
        'nestlet/method.proto',
        'nestlet/options.proto',
      ].flatMap((file) => ['--path', `api/${file}`]),
    ],
    { cwd: repository, stdio: 'inherit' },
  );
  rmSync(output, { recursive: true, force: true });
  cpSync(`${scratch}/sdks/typescript/src/generated`, output, { recursive: true });
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
// protobuf-es mirrors the proto path (`nestlet/machines/v1/machine_pb`); the SDK imports the
// modules of both packages as `generated/machine_pb`, so they move up and their two relative
// imports of the vendored and annotation files follow.
for (const dir of packages) {
  for (const f of readdirSync(`${output}${dir}`)) {
    const code = readFileSync(`${output}${dir}${f}`, 'utf8')
      .replaceAll('"../../../', '"./')
      .replaceAll('"../../', '"./nestlet/');
    writeFileSync(`${output}${f}`, code);
  }
  rmSync(`${output}${dir}`, { recursive: true });
}
// machines.proto only declares the service; the SDK and its tests read the whole package from
// `machines_pb`, as before the messages moved to domain files.
for (const file of files.map((f) => f.split('/').at(-1))) {
  if (file === 'machines.proto' || file === 'workspaces.proto') continue;
  appendFileSync(
    `${output}machines_pb.ts`,
    `export * from './${file.replace('.proto', '_pb')}';\n`,
  );
}
execFileSync(process.execPath, [path('../node_modules/tsdown/dist/run.mjs')], {
  cwd: path('../'),
  stdio: 'inherit',
});
