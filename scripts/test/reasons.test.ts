// Fixture test of check/reasons.ts: the repository passes, each kind of unexplained
// decision fails and is named.
import { afterAll, expect, test } from 'bun:test';
import { checkReasons } from '../check/reasons';
import { mkdtemp, rmrf } from '../lib/fs';
import { root } from '../lib/root';

const tmp = await mkdtemp();
afterAll(() => rmrf(tmp));

async function fixture(
  name: string,
  buf: string,
  linter: string,
  directive: string,
): Promise<string> {
  const dir = `${tmp}/${name}`;
  await Bun.write(`${dir}/buf.yaml`, buf + '\n'); // Bun.write creates the directories
  await Bun.write(`${dir}/api-linter.yaml`, linter + '\n');
  await Bun.write(`${dir}/api/a.proto`, `syntax = "proto3";\n${directive}\nmessage A {}\n`);
  return dir;
}
const goodBuf =
  'lint:\n  except:\n    # reason\n    - X\n  ignore_only:\n    # reason\n    Y:\n      - a.proto';
const goodLinter = '---\n# reason\n- disabled_rules:\n    - core::0127::http-annotation';
const goodProto =
  '// (-- api-linter: core::0192::has-comments=disabled\n//     aip.dev/not-precedent: a reason. --)';
const expectFail = async (dir: Promise<string>, needle: string) =>
  expect((await checkReasons(await dir)).join('\n')).toContain(needle);

test('the repository passes', async () => expect(await checkReasons(root)).toEqual([]));
test('an explained fixture passes', async () =>
  expect(await checkReasons(await fixture('ok', goodBuf, goodLinter, goodProto))).toEqual([]));
test('the command exits 1 on an unexplained decision', async () => {
  const dir = await fixture('exit', 'lint:\n  except:\n    - X', goodLinter, '');
  const p = Bun.spawn([process.execPath, `${root}/scripts/check/reasons.ts`, dir], {
    stdout: 'pipe',
  });
  expect(await p.exited).toBe(1);
  expect(await new Response(p.stdout).text()).toContain('buf.yaml:3');
});
test('buf except without a reason', () =>
  expectFail(fixture('buf-except', 'lint:\n  except:\n    - X', goodLinter, ''), 'buf.yaml:3'));
test('buf ignore_only without a reason', () =>
  expectFail(
    fixture('buf-ignore-only', 'lint:\n  ignore_only:\n    Y:\n      - a.proto', goodLinter, ''),
    'buf.yaml:3',
  ));
test('buf second entry without a reason', () =>
  expectFail(
    fixture('buf-second', 'lint:\n  except:\n    # reason\n    - X\n    - Z', goodLinter, ''),
    'buf.yaml:5',
  ));
test('api-linter.yaml entry without a reason', () =>
  expectFail(
    fixture('linter', goodBuf, '---\n- disabled_rules:\n    - core::0127::http-annotation', ''),
    'api-linter.yaml:2',
  ));
test('in-proto directive without a reason', () =>
  expectFail(
    fixture(
      'directive',
      goodBuf,
      goodLinter,
      '// (-- api-linter: core::0192::has-comments=disabled --)',
    ),
    'a.proto:2',
  ));
