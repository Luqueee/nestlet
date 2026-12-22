// The readable summary of a run; the machine-readable form is the JSON report the runner writes.

export type ExecutionMode = { mode: string; transport: string; connection: string; host: string };

type ReportOutcome = {
  status: string;
  cause?: string;
  reason?: string;
  notes: string[];
  id: string;
};

/** The configured path, not a claim that a skipped scenario started a host. */
export function executionMode(kind: string): ExecutionMode {
  switch (kind) {
    case 'fake':
      return {
        mode: 'external',
        transport: 'unix-socket',
        connection: 'explicit-socket',
        host: 'fake',
      };
    case 'real':
      return {
        mode: 'external',
        transport: 'unix-socket',
        connection: 'explicit-socket',
        host: 'real',
      };
    case 'embedded':
      return {
        mode: 'embedded',
        transport: 'in-process',
        connection: 'private-runtime',
        host: 'embedded',
      };
    default:
      throw new Error(`unknown host kind: ${kind}`);
  }
}

function lifecycleLimitation(steps: unknown[], calls: string): string | undefined {
  if (calls.includes('"call":"host.restart"') || calls.includes('"call":"client.connect"'))
    return 'embedded clients have independent volatile runtimes, not a shared persistent host';
  const detached = steps.some((value) => {
    const step = value as { call?: string; args?: { detached?: boolean }; error?: unknown };
    return step.call === 'start' && step.args?.detached === true && step.error === undefined;
  });
  return detached ? 'embedded machines cannot outlive their runtime' : undefined;
}

export function embeddedLimitation(scenario: {
  host: string[];
  setup?: { system?: Record<string, unknown> };
  steps: unknown[];
}): string | undefined {
  const calls = JSON.stringify(scenario.steps);
  if (!scenario.host.includes('real') && !scenario.host.includes('engine'))
    return `the scenario runs on ${scenario.host.join(' and ')} hosts, not embedded`;
  const lifecycle = lifecycleLimitation(scenario.steps, calls);
  if (lifecycle) return lifecycle;
  const setup = scenario.setup?.system ?? {};
  const unsupported = Object.keys(setup).filter((key) => key !== 'max_machines');
  if (unsupported.length)
    return `embedded runtime cannot apply host configuration: ${unsupported.join(', ')}`;
  if (setup.max_machines !== undefined && calls.includes('"resource_exhausted"'))
    return 'embedded runtime does not expose the requested max_machines limit';
  return undefined;
}

function skippedBy(outcomes: ReportOutcome[]) {
  const causes = new Map<string | undefined, number>();
  for (const { status, cause } of outcomes)
    if (status === 'skipped') causes.set(cause, (causes.get(cause) ?? 0) + 1);
  return [...causes].map(([cause, count]) => `${count} by ${cause}`).join(', ');
}

export function summary(kind: string, outcomes: ReportOutcome[], file: string) {
  const execution = executionMode(kind);
  const count = (status: string) => outcomes.filter((one) => one.status === status).length;
  const skipped = count('skipped');
  const notes = outcomes.flatMap((one) => one.notes.map((note) => `  ${one.id} ${note}`));
  return [
    '',
    `conformance (typescript) on a ${kind} host (${execution.mode}, ${execution.transport}, ${execution.connection}, ${execution.host}): ${count('passed')} passed, ${count('failed')} failed, ${skipped} skipped${skipped ? ` (${skippedBy(outcomes)})` : ''}`,
    ...(notes.length > 0 ? ['scenario notes:', ...notes] : []),
    `report: ${file}`,
  ].join('\n');
}
