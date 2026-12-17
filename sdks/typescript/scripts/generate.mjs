// Regenerates the reply models and the reason table in src/facade from the API description (api/) with nestlet-codegen. With `--check` it
// writes nothing and fails when the committed output differs from what regeneration produces.
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

/** @param {string} relative */
const path = (relative) => fileURLToPath(new URL(relative, import.meta.url));
const protoc = process.env.PROTOC ?? 'protoc';
const api = path('../../../api/');
const output = path('../src/facade/');
// nestlet/host/v1 is the lease service, which has no SDK surface here.
const sources = readdirSync(`${api}nestlet/machines/v1/`)
  .filter((f) => f.endsWith('.proto'))
  .toSorted()
  .map((f) => `nestlet/machines/v1/${f}`);
// Reply messages become the SDK's values; `wire` is where protobuf-es writes the wire bindings.
const parameter = 'wire=../generated';
const check = process.argv.includes('--check');

let plugin = process.env.NESTLET_CODEGEN;
if (plugin === undefined) {
  const repository = path('../../../');
  execFileSync('cargo', ['build', '--quiet', '-p', 'nestlet-codegen'], {
    cwd: repository,
    stdio: 'inherit',
  });
  plugin = `${process.env.CARGO_TARGET_DIR ?? `${repository}target`}/debug/nestlet-codegen`;
}
const include = [`--proto_path=${api}`];

if (check) {
  const scratch = mkdtempSync(`${tmpdir()}/nestlet-codegen-`);
  try {
    const set = `${scratch}/api.pb`;
    execFileSync(
      protoc,
      [
        ...include,
        '--include_imports',
        '--include_source_info',
        `--descriptor_set_out=${set}`,
        ...sources,
      ],
      { stdio: 'inherit' },
    );
    execFileSync(plugin, ['--check', set, output, parameter], { stdio: 'inherit' });
  } catch {
    // The tools already reported on stderr (inherited).
    process.exitCode = 1;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
} else {
  mkdirSync(output, { recursive: true });
  execFileSync(
    protoc,
    [
      ...include,
      `--plugin=protoc-gen-nestlet=${plugin}`,
      `--nestlet_out=${parameter}:${output}`,
      ...sources,
    ],
    { stdio: 'inherit' },
  );
}
