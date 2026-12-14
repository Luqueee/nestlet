import {
  Machine,
  MachineConfigError,
  Network,
  Snapshot,
  SystemDisk,
  Volume,
  type MachineBuilder,
} from '@nestlet/client/machines';

declare const machine: Machine;
declare const disk: SystemDisk;
declare const snapshot: Snapshot;
declare const volume: Volume;
declare const imageLike: { readonly kind: 'image'; readonly name: string };

// `Machine` is a type and a value.
const asValue: typeof Machine = Machine;
const asType: Machine = machine;

export async function accepted(): Promise<void> {
  // A handle or its string, in the kind each parameter expects.
  await Machine.start(disk);
  await Machine.start('base');
  await Machine.fork(machine);
  await Machine.fork('m-1', { memory: '1GiB', cpus: 1 });
  await Machine.restore(snapshot);
  await Machine.restore('s', { name: 'copy' });
  await Snapshot.remove(snapshot);
  await Snapshot.remove('s');
  await Volume.remove(volume);
  await Volume.remove('v');
  await Volume.create('v', 1);
  await Volume.create('v', 1n);
  await Volume.create('v', '64MiB');
  await Machine.start('base', {
    memory: 512,
    network: Network.bridge('br0').dhcp(),
    mounts: [
      { volume, path: '/a' },
      { volume: 'v', path: '/b' },
    ],
  });
  const builder: MachineBuilder = Machine.builder('x');
  builder.memory(2).memory('2GB').memory(2n);
  await SystemDisk.open('base');
  await Snapshot.open('s');
  await Volume.open('v');
  [asValue, asType, MachineConfigError].length.toFixed();
}

export async function rejected(): Promise<void> {
  // @ts-expect-error a Snapshot is not a SystemDisk
  await Machine.start(snapshot);
  // @ts-expect-error a Machine is not a SystemDisk
  await Machine.start(machine);
  // @ts-expect-error a Snapshot is not a Machine or a machine id
  await Machine.fork(snapshot);
  // @ts-expect-error a SystemDisk is not a Machine or a machine id
  await Machine.fork(disk);
  // @ts-expect-error a Machine is not a Snapshot
  await Machine.restore(machine);
  // @ts-expect-error an image-like value is not a Snapshot
  await Machine.restore(imageLike);
  // @ts-expect-error a Volume is not a Snapshot
  await Snapshot.remove(volume);
  // @ts-expect-error a Snapshot is not a Volume
  await Volume.remove(snapshot);
  // @ts-expect-error memory is a size, not an object
  Machine.builder().memory({});
  // @ts-expect-error memory is a size, not an object
  await Machine.start('base', { memory: {} });
  // @ts-expect-error a mount takes a Volume or its name
  await Machine.start('base', { mounts: [{ volume: disk, path: '/a' }] });
  // @ts-expect-error a size is a number, bigint or string
  await Volume.create('v', true);
}
