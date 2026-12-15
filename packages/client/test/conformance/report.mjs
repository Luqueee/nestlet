// The readable summary of a run; the machine-readable form is the JSON report the runner writes.

/** @param {Array<{ status: string, cause?: string, reason?: string, notes: string[], id: string }>} outcomes */
function skippedBy(outcomes) {
  const causes = new Map();
  for (const { status, cause } of outcomes)
    if (status === 'skipped') causes.set(cause, (causes.get(cause) ?? 0) + 1);
  return [...causes].map(([cause, count]) => `${count} by ${cause}`).join(', ');
}

/**
 * @param {string} kind the host kind that ran
 * @param {Array<{ status: string, cause?: string, reason?: string, notes: string[], id: string }>} outcomes
 * @param {string} file where the JSON report was written
 */
export function summary(kind, outcomes, file) {
  const count = (/** @type {string} */ status) =>
    outcomes.filter((one) => one.status === status).length;
  const skipped = count('skipped');
  const notes = outcomes.flatMap((one) => one.notes.map((note) => `  ${one.id} ${note}`));
  return [
    '',
    `conformance (typescript) on a ${kind} host: ${count('passed')} passed, ${count('failed')} failed, ${skipped} skipped${skipped ? ` (${skippedBy(outcomes)})` : ''}`,
    ...(notes.length > 0 ? ['not observable through the SDK:', ...notes] : []),
    `report: ${file}`,
  ].join('\n');
}
