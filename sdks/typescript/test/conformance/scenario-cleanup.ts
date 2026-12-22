import { rmSync } from 'node:fs';
import type { NestletClient } from '../../dist/index.js';
import type { RunningHost } from './hosts.ts';

export async function cleanScenario(
  host: RunningHost,
  opened: NestletClient[],
  scratch: string | undefined,
  previousSocket: string | undefined,
): Promise<unknown[]> {
  if (previousSocket === undefined) delete process.env.NESTLET_SOCKET;
  else process.env.NESTLET_SOCKET = previousSocket;
  const errors: unknown[] = [];
  for (const result of await Promise.allSettled(opened.map((one) => one.close())))
    if (result.status === 'rejected') errors.push(result.reason);
  if (scratch) {
    try {
      rmSync(scratch, { recursive: true, force: true });
    } catch (error) {
      errors.push(error);
    }
  }
  try {
    await host.stop();
  } catch (error) {
    errors.push(error);
  }
  return errors;
}
