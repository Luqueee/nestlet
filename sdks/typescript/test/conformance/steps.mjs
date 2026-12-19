// Runs the steps of one scenario: resolves the arguments, calls the SDK operation, and checks the
// outcome against the step's `expect` or `error`.
import { mismatch, mismatches, plain, resolve } from './values.mjs';
import { observed, operations } from './sdk.mjs';

/** @typedef {import('./values.mjs').Context} Context */

/** @param {string} where @param {string} text */
const failure = (where, text) => new Error(`${where}: ${text}`);

/** @param {unknown} error */
const text = (error) => (error instanceof Error ? error.message : String(error));

/**
 * @param {Record<string, unknown>} wanted @param {{ metadata?: Readonly<Record<string, string>> }} seen @param {Context} context @param {string} where
 * @returns {string[]} notes
 */
function checkMetadata(wanted, seen, context, where) {
  const notes = [];
  for (const [key, value] of Object.entries(wanted)) {
    const why = mismatch(seen.metadata?.[key], value, context);
    if (why) throw failure(where, `metadata ${key}: ${why}`);
  }
  return notes;
}

/**
 * Checks a failed call against the expected `error`.
 * @param {any} expected @param {unknown} error @param {Context} context @param {string} where
 * @returns {string[]} notes
 */
function checkError(expected, error, context, where) {
  const seen = observed(error);
  if (!seen) throw failure(where, `failed with a non-SDK error: ${text(error)}`);
  if (!seen.reasons.includes(expected.reason))
    throw failure(
      where,
      `failed with ${seen.reasons.join(' or ')} (${text(error)}), expected ${expected.reason}`,
    );
  const why =
    expected.detail === undefined
      ? undefined
      : mismatch(seen.detail ?? '', expected.detail, context);
  if (why) throw failure(where, `detail: ${why}`);
  return checkMetadata(expected.metadata ?? {}, seen, context, where);
}

/** @param {unknown} error @param {string} where */
function unexpected(error, where) {
  const seen = observed(error);
  return failure(
    where,
    `failed${seen ? ` with ${seen.reasons.join(' or ')}` : ''}: ${text(error)}`,
  );
}

/** @param {any} step @param {Context} context @param {string} where */
function handleOf(step, context, where) {
  if (step.on === undefined) return undefined;
  const handle = context.vars.get(step.on);
  if (handle === undefined) throw failure(where, `${step.on} was not captured`);
  return handle;
}

/** @param {any} step @param {Context} context @param {Record<string, (args: any, handle?: any) => unknown>} table @param {string} where @returns {Promise<string[]>} notes */
async function runStep(step, context, table, where) {
  const operation = table[step.call];
  if (!operation) throw failure(where, `the TypeScript runner does not map ${step.call}`);
  const handle = handleOf(step, context, where);
  let result;
  try {
    result = await operation(resolve(step.args ?? {}, context), handle);
  } catch (error) {
    if (!step.error) throw unexpected(error, where);
    return checkError(step.error, error, context, where);
  }
  if (step.error) throw failure(where, `succeeded, expected ${step.error.reason}`);
  if (step.capture) context.vars.set(step.capture, result);
  const wrong = mismatches(plain(result), step.expect ?? {}, context);
  if (wrong.length > 0) throw failure(where, wrong.join('; '));
  return [];
}

/** Runs a step, repeating it every 200 ms while `retry` allows. @param {any} step @param {Context} context @param {Record<string, (args: any, handle?: any) => unknown>} table @param {string} where @returns {Promise<string[]>} notes */
async function attempt(step, context, table, where) {
  if (!step.retry) return runStep(step, context, table, where);
  const deadline = Date.now() + Number(resolve(step.retry.withinMs, context));
  for (;;) {
    try {
      return await runStep(step, context, table, where);
    } catch (error) {
      if (Date.now() >= deadline) throw error;
      await new Promise((done) => setTimeout(done, 200));
    }
  }
}

/**
 * @param {{ id: string, steps: any[] }} scenario
 * @param {import('../../dist/index.js').NestletClient} client
 * @param {Context} context
 * @returns {Promise<string[]>} the notes of the run
 */
export async function runSteps(scenario, client, context) {
  let table = operations(client);
  let current = client;
  const notes = [];
  /** @type {Map<string, { ended: Promise<string[]>, awaited: boolean }>} */
  const background = new Map();
  /** @param {any} step @param {string} where @returns {Promise<string[]>} */
  const perform = async (step, where) => {
    if (step.await !== undefined) {
      const pending = background.get(step.await);
      if (!pending) throw failure(where, `nothing is in background as ${step.await}`);
      pending.awaited = true;
      return pending.ended;
    }
    if (step.call === 'client.close') {
      // A real disconnect of the connection, not the abandon of a handle: the host keeps what leases hold.
      await current.close();
      return [];
    }
    if (step.call === 'client.connect') {
      current = context.connect();
      table = operations(current);
      return [];
    }
    if (step.call === 'host.restart') {
      await context.restart();
      current = context.connect();
      table = operations(current);
      return [];
    }
    if (!step.background) return attempt(step, context, table, where);
    const ended = launch(step, context, table, where);
    background.set(step.background.name, { ended, awaited: false });
    return [];
  };
  try {
    for (const [index, step] of scenario.steps.entries())
      notes.push(
        ...(await perform(step, `step ${index + 1} (${step.call ?? `await ${step.await}`})`)),
      );
  } catch (error) {
    const running = [...background].filter(([, { awaited }]) => !awaited).map(([name]) => name);
    if (running.length > 0 && error instanceof Error)
      error.message += ` (still in background: ${running.join(', ')}; the host's teardown ends them)`;
    throw error;
  }
  const never = [...background].filter(([, { awaited }]) => !awaited).map(([name]) => name);
  if (never.length > 0) throw new Error(`background ${never.join(', ')} was never awaited`);
  return [...new Set(notes)];
}

/**
 * Starts a step without waiting for it. It must end within its `withinMs`; the TypeScript SDK has
 * no way to cancel a call, so one that overruns fails the scenario and is left to the host's
 * teardown. Its outcome, failures included, is reported where it is awaited.
 * @param {any} step @param {Context} context @param {Record<string, (args: any, handle?: any) => unknown>} table @param {string} where @returns {Promise<string[]>}
 */
function launch(step, context, table, where) {
  const { name, withinMs } = step.background;
  /** @type {ReturnType<typeof setTimeout> | undefined} */
  let timer;
  const overrun = new Promise((_, reject) => {
    timer = setTimeout(
      () => reject(failure(where, `background ${name} did not end within ${withinMs} ms`)),
      withinMs,
    );
    timer.unref();
  });
  const ended = Promise.race([
    runStep(step, context, table, where).finally(() => clearTimeout(timer)),
    overrun,
  ]);
  ended.catch(() => {}); // reported by the await
  return ended;
}
