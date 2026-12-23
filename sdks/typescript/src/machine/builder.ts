import type { Machine } from '../model/core';
import type { ByteSize, MountOptions } from './options';
import type { Snapshot } from '../facade/snapshot';
import type { SystemDisk } from '../facade/system_disk';
import type { Volume } from '../facade/volume';
import type { Image } from '../facade/image';
import type { NetworkInput } from './plans';
/** Boots a machine from a sealed system disk, a local image or a disk snapshot: exactly one. */
export interface MachineBuilder {
  /** The sealed disk to boot, from `openDisk` or `seal`, or its id. */
  system(disk: SystemDisk | string): MachineBuilder;
  /** Virtual CPUs of the machine; absent defaults to 1, or to the snapshot's. An explicit zero is INVALID_ARGUMENT. */
  cpus(cpus: number): MachineBuilder;
  /** Guest memory in MiB; absent defaults to 512, or to the snapshot's. An explicit zero is INVALID_ARGUMENT. */
  memoryMiB(memoryMiB: number): MachineBuilder;
  /** Like `memoryMiB` but as a size, rounded up to whole MiB. */
  memory(size: ByteSize): MachineBuilder;
  /** Absent means no network. */
  network(plan: NetworkInput): MachineBuilder;
  /**
   * Mounts a directory volume at a guest path; any number of machines can mount one volume at
   * once. Read-write unless `readOnly`; the guest sees the files owned by `guestUid` and
   * `guestGid` (default 0:0). The host validates the path, the overlap and the access.
   */
  mount(volume: Volume | string, path: string, options?: MountOptions): MachineBuilder;
  /**
   * Boot a catalog image instead of a system disk. The
   * machine pins the image's digest until it is destroyed. No bridge network (`nat` is allowed), and the
   * machine cannot be sealed or snapshotted with its memory. Image commands are never run.
   */
  image(image: Image | string): MachineBuilder;
  /**
   * Boot from a snapshot taken without `memory`, or its name. The machine has a disk of its own, and
   * removing the snapshot leaves it running.
   */
  snapshot(snapshot: Snapshot | string): MachineBuilder;
  /**
   * How long start waits for the guest to confirm its network when one was requested.
   * Zero selects the host default (30 s). On expiry the start fails with DEADLINE_EXCEEDED
   * "network not configured: <detail>" and the machine is torn down; no other address, port
   * forward or network is substituted.
   */
  networkTimeoutMs(networkTimeoutMs: number): MachineBuilder;
  /**
   * Publish this guest TCP port (1 to 65535) on a loopback endpoint of the host; zero means no
   * forward. Needs `nat` (INVALID_ARGUMENT without it or with a bridge `network`) and
   * NegotiateCapabilities.tcp_forward (otherwise FAILED_PRECONDITION, reason
   * `unsupported_capability`, metadata `capability`=tcp_forward). The host binds 127.0.0.1 only and
   * picks the host port before QEMU starts without reserving it: if the VM cannot bind it the
   * start fails with the VM's diagnostic, the machine is torn down and no endpoint is reported.
   * More forwards can be added later as further fields.
   */
  forward(forward: number): MachineBuilder;
  /** Retries once after a lost connection; the host replays the original machine. */
  start(): Promise<Machine>;
}
