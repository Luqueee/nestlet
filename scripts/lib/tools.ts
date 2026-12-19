import { output } from './run';

// Tool versions the checks insist on. A change here is a deliberate update of the pin.
export const pins = {
  rust: '1.99.1',
  cargoDeny: '0.22.3',
  openspec: '2.3.0',
  bun: '1.4.2',
  buf: '1.76.0',
  apiLinter: '2.4.1',
};

export function fail(message: string, status = 1): never {
  console.error(message);
  process.exit(status);
}

export function requireTools(tools: string[]): void {
  for (const tool of tools) if (!Bun.which(tool)) fail(`Missing prerequisite: ${tool}`);
}

// Exits unless the command prints `expected` (or, with a prefix, starts with it).
export async function requireVersion(
  cmd: string[],
  expected: string,
  message: string,
  prefix = false,
): Promise<void> {
  const out = await output(cmd);
  if (prefix ? !out.startsWith(expected) : out !== expected) fail(message);
}
