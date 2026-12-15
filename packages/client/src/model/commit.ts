import type { Image, ImageOptions } from './images';

export interface Committable {
  /**
   * Publishes this running image machine's disk as a new local image tagged `tag`: one layer with
   * what it added, changed and deleted, from a crash-consistent view (RAM and processes are not
   * kept). The machine keeps running. Needs `negotiate().commit`; not retried. `MachineError.detail`
   * carries the host's diagnostics.
   */
  commit(tag: string, options?: ImageOptions): Promise<Image>;
}

export interface CommitClient<M> {
  /** `machine` is a machine of this client, or the ID or name of a running machine on the host. */
  commitMachine(machine: M | string, tag: string, options?: ImageOptions): Promise<Image>;
}
