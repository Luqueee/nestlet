// The conformance scenarios of api/conformance: the checker that guards them and the value language
// the runner reads them with. The run itself is `npm run conformance:fake`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { conformanceDir, conformanceProblems } from '../../scripts/check-conformance.mjs';
import { runSteps } from '../conformance/steps.mjs';
import { embeddedLimitation, executionMode, summary } from '../conformance/report.ts';
import { mismatches, resolve } from '../conformance/values.mjs';
import { MachineError } from '../../dist/index.js';

/** @param {Record<string, unknown>} scenario @returns {string[]} */
function problemsOf(scenario) {
  const directory = mkdtempSync(join(tmpdir(), 'conformance-check-'));
  try {
    cpSync(join(conformanceDir, 'scenario.schema.json'), join(directory, 'scenario.schema.json'));
    mkdirSync(join(directory, 'scenarios'));
    writeFileSync(
      join(directory, 'scenarios', 'one.json'),
      JSON.stringify({ scenarios: [scenario] }),
    );
    return conformanceProblems(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

const valid = {
  id: 'volumes.sample',
  title: 'sample',
  verifies: {
    capability: 'shared-directory-volumes',
    requirement: 'Register a host directory',
    scenario: 'Register a directory',
  },
  requires: ['volumes'],
  host: ['fake'],
  steps: [{ call: 'openVolume', args: { volume: 'x' }, error: { reason: 'not_found' } }],
};

await test('reports distinguish explicit external hosts from an in-process runtime', () => {
  for (const [kind, connection, host] of [
    ['fake', 'explicit-socket', 'fake'],
    ['real', 'explicit-socket', 'real'],
  ]) {
    assert.deepEqual(executionMode(kind), {
      mode: 'external',
      transport: 'unix-socket',
      connection,
      host,
    });
    assert.match(summary(kind, [], 'report.json'), new RegExp(`${connection}, ${host}`));
  }
  assert.deepEqual(executionMode('embedded'), {
    mode: 'embedded',
    transport: 'in-process',
    connection: 'private-runtime',
    host: 'embedded',
  });
  assert.throws(() => executionMode('unknown'), /unknown host kind/);
});

await test('embedded skips only scenarios that require an external-host lifecycle or configuration', () => {
  const scenario = { host: ['real'], steps: [{ call: 'start' }] };
  assert.equal(embeddedLimitation(scenario), undefined);
  assert.match(
    embeddedLimitation({ ...scenario, steps: [{ call: 'host.restart' }] }),
    /volatile runtimes/,
  );
  assert.match(
    embeddedLimitation({ ...scenario, steps: [{ call: 'client.connect' }] }),
    /volatile runtimes/,
  );
  assert.match(
    embeddedLimitation({ ...scenario, steps: [{ call: 'start', args: { detached: true } }] }),
    /cannot outlive/,
  );
  assert.equal(
    embeddedLimitation({
      ...scenario,
      steps: [{ call: 'start', args: { detached: true }, error: { reason: 'invalid_argument' } }],
    }),
    undefined,
  );
  assert.match(
    embeddedLimitation({ ...scenario, setup: { system: { nat: false } } }),
    /configuration: nat/,
  );
  assert.match(embeddedLimitation({ ...scenario, host: ['fake'] }), /not embedded/);
  assert.equal(embeddedLimitation({ ...scenario, host: ['engine'] }), undefined);
  assert.match(
    embeddedLimitation({
      ...scenario,
      setup: { system: { max_machines: 1 } },
      steps: [{ error: { reason: 'resource_exhausted' } }],
    }),
    /max_machines/,
  );
});

await test('every scenario of the repository is valid and names an OpenSpec scenario that exists', () => {
  assert.deepEqual(conformanceProblems(), []);
  assert.deepEqual(problemsOf(valid), []);
});

await test('a scenario that names no OpenSpec scenario, operation, capability or reason is refused', () => {
  const verifies = { ...valid.verifies, scenario: 'No such scenario' };
  assert.match(
    problemsOf({ ...valid, verifies }).join('\n'),
    /no "#### Scenario: No such scenario"/,
  );
  assert.match(
    problemsOf({ ...valid, steps: [{ call: 'nope', error: { reason: 'not_found' } }] }).join('\n'),
    /unknown operation nope/,
  );
  assert.match(
    problemsOf({ ...valid, requires: ['teleport'] }).join('\n'),
    /unknown capability teleport/,
  );
  const bad = [{ call: 'openVolume', error: { reason: 'sad' } }];
  assert.match(problemsOf({ ...valid, steps: bad }).join('\n'), /unknown reason sad/);
  const unbound = [{ call: 'inspect', on: 'm' }];
  assert.match(problemsOf({ ...valid, steps: unbound }).join('\n'), /m is not captured yet/);
});

await test('values resolve and match as the README defines', () => {
  const context = { vars: new Map(), unique: new Map(), scratch: tmpdir(), fixtures: {} };
  context.vars.set('volume', { name: 'data', sizeBytes: 5n, tags: ['a', 'b'] });
  assert.equal(resolve({ $var: 'volume.sizeBytes' }, context), 5);
  assert.equal(resolve({ $add: [{ $var: 'volume.sizeBytes' }, 1] }, context), 6);
  assert.equal(resolve({ $unique: 'v' }, context), resolve({ $unique: 'v' }, context));
  assert.deepEqual(
    resolve({ $bytes: { length: 258 } }, context).subarray(255),
    Uint8Array.of(255, 0, 1),
  );
  const result = { name: 'data', stdout: new TextEncoder().encode('hi\n'), tags: ['a', 'b'] };
  assert.deepEqual(
    mismatches(
      result,
      {
        name: { $var: 'volume.name' },
        stdout: { $text: 'hi\n' },
        tags: { $length: { $var: 'volume.tags.length' } },
        missing: { $exists: false },
        '.': { $ne: {} },
      },
      context,
    ),
    [],
  );
  assert.equal(
    mismatches(result, { name: { $ne: 'data' }, stdout: { $text: 'ho' } }, context).length,
    2,
  );
});

/** @param {string} reason @param {Record<string, string>} metadata */
const errorScenario = (reason, metadata) => ({
  id: 'errors.exact',
  steps: [{ call: 'negotiate', error: { reason, metadata } }],
});

await test('conformance rejects a wrong reason or metadata even when the error kind matches', async () => {
  const failure = new MachineError('negotiate', 10, {
    kind: 'internal',
    reason: 'aborted',
    metadata: { property: 'cpu' },
  });
  /* eslint-disable typescript/no-unsafe-type-assertion */
  const client = /** @type {import('../../dist/index.js').NestletClient} */ (
    /** @type {unknown} */ ({
      machines: {
        negotiate: () => {
          throw failure;
        },
      },
    })
  );
  /* eslint-enable typescript/no-unsafe-type-assertion */
  const context = { vars: new Map(), unique: new Map(), scratch: '', fixtures: {} };
  await runSteps(errorScenario('aborted', { property: 'cpu' }), client, context);
  await assert.rejects(runSteps(errorScenario('cancelled', { property: 'cpu' }), client, context));
  await assert.rejects(runSteps(errorScenario('aborted', { property: 'memory' }), client, context));
});

/** @param {number} withinMs */
const retried = (withinMs) => ({
  call: 'negotiate',
  expect: { machineLeaseMs: 2 },
  retry: { withinMs },
});

await test('a retried step is repeated until it holds, and its last mismatch is reported when the bound passes', async () => {
  let calls = 0;
  // A stub with the one operation the step calls.
  /* eslint-disable typescript/no-unsafe-type-assertion */
  const client = /** @type {import('../../dist/index.js').NestletClient} */ (
    /** @type {unknown} */ ({
      machines: { negotiate: () => ({ machineLeaseMs: ++calls < 3 ? 1 : 2 }) },
    })
  );
  /* eslint-enable typescript/no-unsafe-type-assertion */
  const context = { vars: new Map(), unique: new Map(), scratch: '', fixtures: {} };
  await runSteps({ id: 'x', steps: [retried(5000)] }, client, context);
  assert.equal(calls, 3);
  calls = -1000;
  await assert.rejects(
    runSteps({ id: 'x', steps: [retried(300)] }, client, context),
    /machineLeaseMs: 1 is not 2/,
  );
});

await test('an input item with `after` waits for output that arrives later and fails naming the text', async () => {
  const { capture } = await import('../conformance/capture.mjs');
  const enc = new TextEncoder();
  async function* slow() {
    yield enc.encode('ready\npty-size 24 ');
    await new Promise((r) => setTimeout(r, 30));
    yield enc.encode('80');
  }
  const out = capture(slow());
  await out.waitFor('pty-size 24 80');
  assert.equal((await out.done).toString(), 'ready\npty-size 24 80');
  await assert.rejects(out.waitFor('never'), /ended without "never".*pty-size 24 80/);

  async function* silent() {
    yield enc.encode('hello');
    await new Promise((r) => setTimeout(r, 500));
  }
  await assert.rejects(
    capture(silent()).waitFor('never', 50),
    /did not contain "never" within 50 ms.*"hello"/,
  );
});
