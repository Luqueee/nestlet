// Runs the language-neutral scenarios of api/conformance against a fake or a real host with this
// SDK, and writes the report: per scenario passed, failed or skipped, and the execution mode.
//   node test/conformance/run.ts --host fake|real|embedded [--report FILE] [--only TEXT] [--id ID] [--shard I/N]
// --shard I/N runs every Nth scenario (of those --only selects) starting at the I-th, so N runs
// with I = 1..N cover the suite exactly once.
// The exit status is nonzero when a scenario failed or the run could not start.
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import { createNestletClient } from '../../dist/index.js';
import type { NestletClient } from '../../dist/index.js';
import { conformanceDir } from '../../scripts/check-conformance.mjs';
import { faultHostBinary, hostBinary, startFake, startReal } from './hosts.ts';
import { prepareSystemDisk, startEmbedded } from './embedded-host.ts';
import type { RunningHost, SystemLimits } from './hosts.ts';
import { runSteps } from './steps.mjs';
import { embeddedLimitation, executionMode, summary } from './report.ts';
import { cleanScenario } from './scenario-cleanup.ts';
import type { ExecutionMode } from './report.ts';

type Scenario = {
  id: string;
  title: string;
  verifies: object;
  requires: string[];
  host: string[];
  fixtures?: string[];
  setup?: { system?: SystemLimits };
  steps: unknown[];
};
type Outcome = {
  id: string;
  title: string;
  verifies: object;
  host: string;
  execution: ExecutionMode;
  status: 'passed' | 'failed' | 'skipped';
  cause?: string;
  reason?: string;
  notes: string[];
  durationMs: number;
};

/** @returns {Scenario[]} */
function loadScenarios(): Scenario[] {
  const directory = join(conformanceDir, 'scenarios');
  return readdirSync(directory)
    .filter((name) => name.endsWith('.json'))
    .toSorted()
    .flatMap((name) => JSON.parse(readFileSync(join(directory, name), 'utf8')).scenarios);
}

/** A capability the host reports: a true flag, a nonzero limit or a non-empty list. @param {any} capabilities @param {string} name */
function reports(capabilities: object, name: string) {
  const value = Reflect.get(
    capabilities,
    name.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase()),
  );
  return Array.isArray(value) ? value.length > 0 : Boolean(value);
}

function missingFixture(kind: string, name: string): string {
  const hint =
    kind === 'embedded' && (name === 'system_disk' || name === 'system_disk_image')
      ? ' (set NESTLET_TEST_SYSTEM_DISK)'
      : '';
  return `the ${kind} host provides no ${name}${hint}`;
}

async function runScenario(
  scenario: Scenario,
  kind: string,
  { host, scratch, opened }: { host: RunningHost; scratch: string; opened: NestletClient[] },
): Promise<Partial<Outcome>> {
  const open = () => createNestletClient(host.socket ? { socketPath: host.socket } : undefined);
  const client = open();
  opened.push(client);
  await prepareSystemDisk(scenario.fixtures ?? [], kind, host, client);
  const absent = (scenario.fixtures ?? []).find((name) => host.fixtures[name] === undefined);
  if (absent)
    return {
      status: 'skipped',
      cause: 'fixture',
      reason: missingFixture(kind, absent),
    };
  const capabilities = await client.machines.negotiate();
  const lacking = scenario.requires.find((name) => !reports(capabilities, name));
  if (lacking)
    return {
      status: 'skipped',
      cause: 'capability',
      reason: `the host does not report ${lacking}`,
    };
  if (host.socket) process.env.NESTLET_SOCKET = host.socket;
  const notes = await runSteps(scenario, client, {
    vars: new Map(),
    unique: new Map(),
    scratch,
    fixtures: host.fixtures,
    restart: () => host.restart(),
    connect: () => {
      const another = open();
      opened.push(another);
      return another;
    },
  });
  if (kind === 'embedded' && scenario.setup?.system?.max_machines !== undefined)
    notes.push(
      `embedded runtime uses its own capacity, not setup.max_machines=${scenario.setup.system.max_machines}`,
    );
  return { status: 'passed', notes };
}

/** Starts the host of this scenario and runs it, or says why it is skipped. */
async function execute(
  scenario: Scenario,
  kind: string,
  start: (limits?: SystemLimits) => Promise<RunningHost>,
): Promise<Partial<Outcome>> {
  const host = await start(scenario.setup?.system);
  const previousSocket = process.env.NESTLET_SOCKET;
  let scratch: string | undefined;
  let primary: unknown;
  let failed = false;
  let result: Partial<Outcome> = {};
  const opened: NestletClient[] = [];
  try {
    scratch = mkdtempSync(join(tmpdir(), 'nc-scratch-'));
    result = await runScenario(scenario, kind, { host, scratch, opened });
  } catch (error) {
    failed = true;
    primary = error;
  }
  const cleanup = await cleanScenario(host, opened, scratch, previousSocket);
  if (cleanup.length) {
    const errors = failed ? [primary, ...cleanup] : cleanup;
    throw new AggregateError(
      errors,
      errors.map((error) => (error instanceof Error ? error.message : String(error))).join('; '),
      { cause: primary },
    );
  }
  if (failed) throw primary;
  return result;
}

/** @param {Scenario} scenario @param {string} kind @param {Parameters<typeof execute>[2]} start @returns {Promise<Outcome>} */
async function outcomeOf(
  scenario: Scenario,
  kind: string,
  start: Parameters<typeof execute>[2],
): Promise<Outcome> {
  const began = performance.now();
  let result: Partial<Outcome>;
  const limitation = kind === 'embedded' ? embeddedLimitation(scenario) : undefined;
  if (limitation) result = { status: 'skipped', cause: 'execution mode', reason: limitation };
  else if (scenario.fixtures?.includes('fault_host') && !(kind === 'real' && faultHostBinary()))
    result = {
      status: 'skipped',
      cause: 'fixture',
      reason: `the ${kind} host provides no fault_host (set NESTLET_FAULT_HOST_BIN)`,
    };
  else if (kind !== 'embedded' && !scenario.host.includes(kind))
    result = {
      status: 'skipped',
      cause: 'host kind',
      reason: `the scenario runs on ${scenario.host.join(' and ')} hosts, not ${kind}`,
    };
  else
    result = await execute(scenario, kind, start).catch((error) => ({
      status: /** @type {const} */ ('failed'),
      reason: error instanceof Error ? error.message : String(error),
    }));
  const { id, title, verifies } = scenario;
  return {
    id,
    title,
    verifies,
    host: kind,
    execution: executionMode(kind),
    status: 'failed',
    notes: [],
    ...result,
    durationMs: Math.round(performance.now() - began),
  };
}

/** The scenarios whose id contains `only` (and equals `id` when given), then every Nth of them starting at the I-th (`I/N`). */
function selectScenarios(only: string, shard: string, id?: string): Scenario[] {
  const [index, count] = shard.split('/').map(Number);
  if (
    index === undefined ||
    count === undefined ||
    !Number.isInteger(index) ||
    !Number.isInteger(count) ||
    index < 1 ||
    index > count
  )
    throw new Error('--shard I/N needs 1 <= I <= N');
  return loadScenarios()
    .filter((one) => one.id.includes(only) && (id === undefined || one.id === id))
    .filter((_, position) => position % count === index - 1);
}

/** Select the explicit external host or the packaged embedded runtime. */
function starter(kind: string) {
  if (kind === 'embedded') return () => startEmbedded();
  if (kind === 'real') return startReal;
  if (kind !== 'fake') throw new Error('--host fake|real|embedded is required');
  const bin = hostBinary();
  return (limits?: SystemLimits) => startFake(bin, limits);
}

async function main() {
  const { values } = parseArgs({
    options: {
      host: { type: 'string' },
      report: { type: 'string' },
      only: { type: 'string' },
      id: { type: 'string' },
      shard: { type: 'string' },
    },
  });
  const kind = values.host;
  if (!kind) throw new Error('--host fake|real|embedded is required');
  const start = starter(kind);
  const outcomes = [];
  const selected = selectScenarios(values.only ?? '', values.shard ?? '1/1', values.id);
  for (const scenario of selected) {
    const outcome = await outcomeOf(scenario, kind, start);
    outcomes.push(outcome);
    console.log(
      `${outcome.status.toUpperCase().padEnd(7)} ${outcome.id}${outcome.reason ? `: ${outcome.reason}` : ''}`,
    );
  }
  const report = {
    host: kind,
    execution: executionMode(kind),
    sdk: 'typescript',
    startedAt: new Date().toISOString(),
    outcomes,
  };
  const file = values.report ?? `conformance-report.${kind}.json`;
  mkdirSync(join(file, '..'), { recursive: true });
  writeFileSync(file, `${JSON.stringify(report, null, 2)}\n`);
  console.log(summary(kind, outcomes, file));
  process.exitCode = outcomes.some((outcome) => outcome.status === 'failed') ? 1 : 0;
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
});
