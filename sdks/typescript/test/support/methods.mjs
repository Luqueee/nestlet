import { MachinesService } from '../../dist/generated/machines_pb.js';

const m = MachinesService.method;

/** The wire name of the service, as it appears in a gRPC path. */
export const typeName = MachinesService.typeName;

/** The methods of the service under the names the tests give them. */
export const methods = {
  negotiate: m.negotiateCapabilities,
  openDisk: m.getDisk,
  start: m.createMachine,
  inspect: m.getMachine,
  exec: m.execMachineCommand,
  readFile: m.downloadMachineFile,
  writeFile: m.uploadMachineFile,
  stop: m.stopMachine,
  seal: m.sealMachine,
  own: m.ownMachine,
  destroy: m.deleteMachine,
  restart: m.restartMachine,
  fork: m.forkMachine,
  snapshot: m.createSnapshot,
  listSnapshots: m.listSnapshots,
  openSnapshot: m.getSnapshot,
  removeSnapshot: m.deleteSnapshot,
  restore: m.restoreSnapshot,
  createVolume: m.createVolume,
  openVolume: m.getVolume,
  removeVolume: m.deleteVolume,
  loadImage: m.loadImage,
  saveImage: m.saveImage,
  listImages: m.listImages,
  inspectImage: m.inspectImage,
  tagImage: m.tagImage,
  removeImage: m.removeImage,
  pullImage: m.pullImage,
  pruneImages: m.pruneImages,
  buildImage: m.buildImage,
  commitMachine: m.publishMachineImage,
};
