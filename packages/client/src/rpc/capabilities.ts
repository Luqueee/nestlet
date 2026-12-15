import type { NegotiateResponse } from '../generated/machines_pb';
import type { HostCapabilities } from '../model/core';

export function capabilities(reply: NegotiateResponse): HostCapabilities {
  return {
    systemDisks: reply.systemDisks,
    bridgeNetwork: reply.bridgeNetwork,
    bridges: [...reply.bridges],
    ...(reply.defaultBridge ? { defaultBridge: reply.defaultBridge } : {}),
    natNetwork: reply.natNetwork,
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
    commit: reply.commit,
    buildNetworks: [...reply.buildNetworks],
    maxContextBytes: Number(reply.maxContextBytes),
  };
}
