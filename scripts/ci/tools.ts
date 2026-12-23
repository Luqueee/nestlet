// Install pinned CI tools into $RUNNER_TEMP/tools and expose them to later steps.
// Usage: bun run setup:ci [protoc] [deny] [openspec] [go-plugins] [buf] [api-linter] [gorelease] [zig] [zigbuild] [shellcheck] [uv]
import { append, mkdirp, mkdtemp } from '../lib/fs';
import { sha256File } from '../lib/hash';
import { exec } from '../lib/run';
import { fail } from '../lib/tools';

const tools = `${Bun.env.RUNNER_TEMP || (await mkdtemp())}/tools`;
await mkdirp(`${tools}/bin`);
const pathFile = Bun.env.GITHUB_PATH || '/dev/null';
const envFile = Bun.env.GITHUB_ENV || '/dev/null';

async function must(
  cmd: string[],
  env?: Record<string, string>,
  stdout: 'inherit' | 'ignore' = 'inherit',
): Promise<void> {
  const { status } = await exec(cmd, { env, stdout });
  if (status) process.exit(status);
}
async function fetchTo(url: string, sha256: string, destination: string): Promise<void> {
  await must(['curl', '-fsSL', '--retry', '3', '-o', destination, url]);
  if ((await sha256File(destination)) !== sha256)
    fail(`${destination}: SHA-256 mismatch for ${url}`);
}
const goInstall = (pkg: string) => must(['go', 'install', pkg], { GOBIN: `${tools}/bin` });
const exposeBin = (dir: string) => append(pathFile, `${dir}\n`);

for (const tool of Bun.argv.slice(2)) {
  switch (tool) {
    case 'protoc': {
      // 36.2
      const [platform, digest] =
        {
          darwin: [
            'osx-aarch_64',
            '9cd98a532c5c5e0c4161314de0225de27e4c8a323917b6ea7b1b714d3ae23466',
          ],
          win32: ['win64', 'f0c128dc0d8492eceece83bb459a4c0e316764b929ffbf1aa416357fd644edd3'],
        }[process.platform as string] ??
        ['linux-x86_64', '121f6c7afe1d4d0e3ea6aab9432038599250134cbf4474cb1167d2c7decd4278'];
      await fetchTo(
        `https://github.com/protocolbuffers/protobuf/releases/download/v36.2/protoc-36.2-${platform}.zip`,
        digest,
        `${tools}/protoc.zip`,
      );
      await mkdirp(`${tools}/protoc`);
      // The Windows runners have no unzip, and the tar of Git does not read zip files.
      await must(
        process.platform === 'win32'
          ? ['C:/Windows/System32/tar.exe', '-xf', `${tools}/protoc.zip`, '-C', `${tools}/protoc`]
          : ['unzip', '-q', `${tools}/protoc.zip`, '-d', `${tools}/protoc`],
      );
      await append(envFile, `PROTOC=${tools}/protoc/bin/protoc\n`);
      break;
    }
    case 'deny': {
      // 0.22.3
      const dir = 'cargo-deny-0.22.3-x86_64-unknown-linux-musl';
      await fetchTo(
        `https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/${dir}.tar.gz`,
        'f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c',
        `${tools}/deny.tgz`,
      );
      await must([
        'tar',
        'xzf',
        `${tools}/deny.tgz`,
        '-C',
        `${tools}/bin`,
        '--strip-components=1',
        `${dir}/cargo-deny`,
      ]);
      await exposeBin(`${tools}/bin`);
      break;
    }
    case 'go-plugins': // protoc-gen-go 1.36.10, protoc-gen-go-grpc 1.5.1 (needs `go`, from setup-go)
      await goInstall('google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.10');
      await goInstall('google.golang.org/grpc/cmd/protoc-gen-go-grpc@v1.5.1');
      await exposeBin(`${tools}/bin`);
      break;
    case 'buf': // 1.76.0
      await fetchTo(
        'https://github.com/bufbuild/buf/releases/download/v1.76.0/buf-Linux-x86_64',
        'a5207dc47826c273d84ce310b803e802c44d5de7d00e999ab3f240905696a0b8',
        `${tools}/bin/buf`,
      );
      await must(['chmod', '+x', `${tools}/bin/buf`]);
      await exposeBin(`${tools}/bin`);
      break;
    case 'api-linter': // 2.4.1 (needs `go`; its go.mod asks for Go 1.26, which the go command downloads)
      await goInstall('github.com/googleapis/api-linter/v2/cmd/api-linter@v2.4.1');
      await exposeBin(`${tools}/bin`);
      break;
    case 'gorelease': // golang.org/x/exp pseudo-version of 2026-12-18 (needs `go`), the Go API check of release:check-sdk
      await goInstall('golang.org/x/exp/cmd/gorelease@v0.0.0-20261218190411-d2ce13eaf1d9');
      await exposeBin(`${tools}/bin`);
      break;
    case 'openspec': // 2.3.0
      await must(
        [
          'npm',
          'install',
          '--prefix',
          `${tools}/openspec`,
          '--save-exact',
          '--no-audit',
          '--no-fund',
          '@fission-ai/openspec@2.3.0',
        ],
        {},
        'ignore',
      );
      await exposeBin(`${tools}/openspec/node_modules/.bin`);
      break;
    case 'zig': // 0.14.1, the musl C compiler and linker of the guest assets (guest:build)
      await fetchTo(
        'https://ziglang.org/download/0.14.1/zig-x86_64-linux-0.14.1.tar.xz',
        '24aeeec8af16c381934a6cd7d95c807a8cb2cf7df9fa40d359aa884195c4716c',
        `${tools}/zig.txz`,
      );
      await must(['tar', 'xJf', `${tools}/zig.txz`, '-C', tools]);
      await exposeBin(`${tools}/zig-x86_64-linux-0.14.1`);
      break;
    case 'shellcheck': // 0.12.0
      await fetchTo(
        'https://github.com/koalaman/shellcheck/releases/download/v0.12.0/shellcheck-v0.12.0.linux.x86_64.tar.xz',
        '28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754',
        `${tools}/shellcheck.txz`,
      );
      await must(['tar', 'xJf', `${tools}/shellcheck.txz`, '-C', tools]);
      await exposeBin(`${tools}/shellcheck-v0.12.0`);
      break;
    case 'uv': // 0.13.17, the Python versions and dependencies of sdks/python
      await fetchTo(
        'https://github.com/astral-sh/uv/releases/download/0.13.17/uv-x86_64-unknown-linux-musl.tar.gz',
        'fc144c577172cbfa374cba6d7c5495007e9d176cc8eea57b028797e8cce817d5',
        `${tools}/uv.tgz`,
      );
      await must(['tar', 'xzf', `${tools}/uv.tgz`, '-C', `${tools}/bin`, '--strip-components=1']);
      await exposeBin(`${tools}/bin`);
      break;
    case 'zigbuild': // cargo-zigbuild 0.24.0 (needs `cargo`)
      await must(['cargo', 'install', '--locked', '--root', tools, 'cargo-zigbuild@0.24.0']);
      await exposeBin(`${tools}/bin`);
      break;
    default:
      fail(`unknown tool: ${tool}`, 2);
  }
}
