// Checks the conformance scenarios of api/conformance: each suite file validates against the JSON
// Schema, ids are unique, every `verifies` names a real `#### Scenario:` of an OpenSpec spec,
// and every operation, capability, reason, variable and fixture a scenario names exists.
import Ajv from 'ajv';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../', import.meta.url));
export const conformanceDir = join(root, 'api', 'conformance');

/** @param {string} file */
const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

/** @param {string} directory @param {(name: string) => boolean} keep @returns {string[]} */
function filesUnder(directory, keep) {
  if (!existsSync(directory)) return [];
  return readdirSync(directory, { withFileTypes: true, recursive: true })
    .filter((entry) => entry.isFile() && keep(entry.name))
    .map((entry) => join(entry.parentPath, entry.name));
}

/**
 * The scenarios of every spec an OpenSpec check knows, as `capability/requirement/scenario`:
 * the canonical specs and the specs of open (not archived) changes.
 * @returns {Set<string>}
 */
export function specScenarios() {
  const found = new Set();
  const specs = [
    ...filesUnder(join(root, 'openspec', 'specs'), (name) => name === 'spec.md'),
    ...filesUnder(join(root, 'openspec', 'changes'), (name) => name === 'spec.md').filter(
      (file) => !file.includes(join('openspec', 'changes', 'archive')),
    ),
  ];
  for (const file of specs) {
    const capability = basename(dirname(file));
    let requirement = '';
    for (const line of readFileSync(file, 'utf8').split('\n')) {
      if (line.startsWith('### Requirement: ')) requirement = line.slice(17).trim();
      else if (line.startsWith('#### Scenario: '))
        found.add(`${capability}/${requirement}/${line.slice(15).trim()}`);
    }
  }
  return found;
}

/** The names scenarios may use: the operations of `operations.json`, the capabilities and error reasons of the API description. */
export function apiVocabulary() {
  const protos = join(root, 'api', 'nestlet');
  const read = (/** @type {string} */ name) =>
    readFileSync(join(protos, 'machines', 'v1', name), 'utf8');
  const operations = new Set(
    JSON.parse(readFileSync(join(root, 'api', 'conformance', 'operations.json'), 'utf8')),
  );
  const response =
    read('capabilities.proto').split('message NegotiateCapabilitiesResponse')[1] ?? '';
  const capabilities = new Set(
    [...response.matchAll(/^\s+(?:repeated )?\w+ (\w+) = \d+/gm)].map((m) => m[1]),
  );
  const reasons = new Set(
    [...read('errors.proto').matchAll(/ERROR_REASON_(\w+) = \d+/g)].map((m) =>
      (m[1] ?? '').toLowerCase(),
    ),
  );
  return { operations, capabilities, reasons };
}

/** @param {unknown} value @param {(key: string, node: unknown) => void} visit */
function walk(value, visit) {
  if (Array.isArray(value)) for (const item of value) walk(item, visit);
  else if (value && typeof value === 'object') {
    for (const [key, node] of Object.entries(value)) {
      visit(key, node);
      walk(node, visit);
    }
  }
}

/** The names a value reads: `$var` roots and `$fixture` names. @param {unknown} value */
function references(value) {
  const vars = [];
  const fixtures = [];
  const files = [];
  walk(value, (key, node) => {
    if (key === '$var' && typeof node === 'string') vars.push(node.split('.')[0]);
    if (key === '$fixture' && typeof node === 'string') fixtures.push(node);
    if (key === '$file' && typeof node === 'string') files.push(node);
  });
  return { vars, fixtures, files };
}

/** Steps that act on a handle or an SDK call outside `operations.json`. */
const localCalls = new Set([
  'abandon',
  'open',
  'refresh',
  'connect',
  'client.close',
  'client.connect',
  'host.restart',
  'machines.workload',
]);

/** The variables, fixtures and files a step reads must exist. @param {any} scenario @param {any} step @param {Set<string>} bound @param {string} at @returns {string[]} */
function referenceProblems(scenario, step, bound, at) {
  const problems = [];
  const used = references({
    args: step.args,
    expect: step.expect,
    error: step.error,
    retry: step.retry,
  });
  for (const name of used.vars)
    if (!bound.has(name)) problems.push(`${at}: $var ${name} is not captured yet`);
  for (const name of used.fixtures)
    if (!(scenario.fixtures ?? []).includes(name))
      problems.push(`${at}: $fixture ${name} is not declared in fixtures`);
  for (const file of used.files)
    if (!existsSync(join(conformanceDir, 'fixtures', file)))
      problems.push(`${at}: no fixture file ${file}`);
  return problems;
}

/**
 * The rules of `background` and `await` steps; `background` maps a name to whether it was awaited.
 * @param {any} step @param {Map<string, boolean>} background @param {string} at @returns {string[]}
 */
function backgroundProblems(step, background, at) {
  const problems = [];
  if (step.await !== undefined) {
    if (Object.keys(step).some((key) => key !== 'await' && key !== 'note'))
      problems.push(`${at}: an await step holds nothing but await`);
    if (!background.has(step.await)) problems.push(`${at}: nothing in background as ${step.await}`);
    else if (background.get(step.await)) problems.push(`${at}: ${step.await} is awaited twice`);
    background.set(step.await, true);
  } else if (step.background) {
    if (background.has(step.background.name))
      problems.push(`${at}: background name ${step.background.name} is used twice`);
    if (step.retry) problems.push(`${at}: a background step cannot retry`);
    background.set(step.background.name, false);
  }
  return problems;
}

/** @param {any} step @param {ReturnType<typeof apiVocabulary>} api @param {Set<string>} bound @param {string} at @returns {string[]} */
function callProblems(step, api, bound, at) {
  const problems = [];
  if (!api.operations.has(step.call) && !localCalls.has(step.call))
    problems.push(`${at}: unknown operation ${step.call}`);
  if (step.on && !bound.has(step.on)) problems.push(`${at}: ${step.on} is not captured yet`);
  if (step.error && !api.reasons.has(step.error.reason))
    problems.push(`${at}: unknown reason ${step.error.reason}`);
  return problems;
}

/** @param {any} scenario @param {ReturnType<typeof apiVocabulary>} api @returns {string[]} */
function stepProblems(scenario, api) {
  const problems = [];
  const bound = new Set();
  const background = new Map(); // name -> awaited yet
  for (const [index, step] of scenario.steps.entries()) {
    const at = `${scenario.id} step ${index + 1}`;
    problems.push(...backgroundProblems(step, background, at));
    if (step.await !== undefined) continue;
    problems.push(...callProblems(step, api, bound, at));
    if (step.capture) bound.add(step.capture); // expectations may read the result they capture
    problems.push(...referenceProblems(scenario, step, bound, at));
  }
  for (const [name, awaited] of background)
    if (!awaited) problems.push(`${scenario.id}: background ${name} is never awaited`);
  return problems;
}

/** `setup.system.faults` and the fixture `fault_host` go together, on a real host only. @param {any} scenario @returns {string[]} */
function faultProblems(scenario) {
  const faults = Boolean(scenario.setup?.system?.faults);
  const fixture = Boolean(scenario.fixtures?.includes('fault_host'));
  return faults === fixture
    ? []
    : [`${scenario.id}: setup.system.faults needs the fixture fault_host and the reverse`];
}

/** @param {any} scenario @param {ReturnType<typeof apiVocabulary>} api @param {Set<string>} specs */
function scenarioProblems(scenario, api, specs) {
  const { capability, requirement, scenario: title } = scenario.verifies;
  const problems = [...stepProblems(scenario, api), ...faultProblems(scenario)];
  if (!specs.has(`${capability}/${requirement}/${title}`))
    problems.push(
      `${scenario.id}: no "#### Scenario: ${title}" under "### Requirement: ${requirement}" of ${capability}`,
    );
  for (const name of scenario.requires)
    if (!api.capabilities.has(name)) problems.push(`${scenario.id}: unknown capability ${name}`);
  if (scenario.host.includes('fake') && scenario.fixtures?.length)
    problems.push(`${scenario.id}: a fake host provides no ${scenario.fixtures.join(', ')}`);
  return problems;
}

/** Every problem of the scenarios under `directory`; none means they are valid. */
export function conformanceProblems(directory = conformanceDir) {
  const ajv = new Ajv({
    allErrors: true,
    strict: true,
    strictRequired: false,
    allowUnionTypes: true,
  });
  const validate = ajv.compile(readJson(join(directory, 'scenario.schema.json')));
  const api = apiVocabulary();
  const specs = specScenarios();
  const problems = [];
  const ids = new Set();
  for (const file of filesUnder(join(directory, 'scenarios'), (name) => name.endsWith('.json'))) {
    const suite = readJson(file);
    if (!validate(suite)) {
      for (const error of validate.errors ?? [])
        problems.push(`${file}${error.instancePath}: ${error.message}`);
      continue;
    }
    for (const scenario of suite.scenarios) {
      if (ids.has(scenario.id)) problems.push(`${scenario.id}: duplicate id`);
      ids.add(scenario.id);
      problems.push(...scenarioProblems(scenario, api, specs));
    }
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const problems = conformanceProblems();
  for (const problem of problems) console.error(problem);
  process.exitCode = problems.length > 0 ? 1 : 0;
}
