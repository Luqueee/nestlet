import type { NegotiateResponse } from '../generated/machines_pb.js';
import type { HostCapabilities } from '../model.js';

export function capabilities(reply: NegotiateResponse): HostCapabilities {
  return {
    systemDisks: reply.systemDisks,
    bridgeNetwork: reply.bridgeNetwork,
    bridges: [...reply.bridges],
    liveDiskCapture: reply.liveDiskCapture,
    memoryCheckpoint: reply.memoryCheckpoint,
    volumes: reply.volumes,
    maxVolumeBytes: reply.maxVolumeBytes,
    images: reply.images,
    hostId: reply.hostId,
    maxArchiveBytes: reply.maxArchiveBytes,
    imagePull: reply.imagePull,
    registries: [...reply.registries],
    machineLeaseMs: reply.machineLeaseMs,
    files: reply.files,
    maxFileBytes: Number(reply.maxFileBytes),
    build: reply.build,
    buildNetworks: [...reply.buildNetworks],
    maxContextBytes: Number(reply.maxContextBytes),
  };
}
