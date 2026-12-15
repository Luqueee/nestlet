import type { MachinesApi } from '../rpc/connection';

/** What machine operations use of the host connection: it opens on first use. */
export interface Transport {
  readonly machines: () => Promise<MachinesApi>;
  readonly signal: AbortSignal;
}
