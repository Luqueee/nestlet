import {
  Image,
  Machine,
  InvalidReferenceError,
  MachineConfigError,
  Network,
  Snapshot,
  SystemDisk,
  Volume,
  type BuiltImage,
  type MachineFailureKind,
  type MachineNetwork,
  type NetworkState,
  type MachineBuilder,
} from 'nestlet/machines';

declare const machine: Machine;
declare const disk: SystemDisk;
declare const snapshot: Snapshot;
declare const volume: Volume;
declare const image: Image;
declare const imageLike: { readonly kind: 'image'; readonly name: string };

// `Machine` is a type and a value.
const asValue: typeof Machine = Machine;
const asType: Machine = machine;

export async function accepted(): Promise<void> {
  // A handle or its string, in the kind each parameter expects.
  await Machine.start(disk);
  await Machine.start('base');
  // An Image handle or `{ image }` boots an image; a bare string is a disk id.
  await Machine.start(image);
  await Machine.start({ image: 'app:1' }, { cpus: 2, memory: '1GiB', name: 'a' });
  const imageMachine: MachineBuilder = Machine.builder().image(image).image('sha256:abc');
  const digest: string | undefined = machine.imageDigest;
  [imageMachine, digest].length.toFixed();
  await Machine.fork(machine);
  await Machine.fork(machine, { volumeMode: 'copy' });
  await machine.snapshot('s', { memory: true, volumeMode: 'shared' });
  await Machine.fork('m-1', { memory: '1GiB', cpus: 1 });
  await Machine.restore(snapshot);
  await Machine.restore('s', { name: 'copy' });
  await Machine.start(disk, { network: 'dhcp', networkTimeoutMs: 45_000 });
  await machine.refresh();
  const ip: string | undefined = machine.ip;
  const observed: MachineNetwork | undefined = machine.network;
  const netState: NetworkState | undefined = observed?.state;
  const timeout: MachineFailureKind = 'network-timeout';
  [ip, netState, timeout, Machine.builder().networkTimeoutMs(1)].length.toFixed();
  await Snapshot.remove(snapshot);
  await Snapshot.remove('s');
  await Volume.remove(volume);
  await Volume.remove('v');
  await Volume.create('v');
  await Volume.create('v', { path: '/srv/v' });
  await Machine.start('base', {
    memory: 512,
    network: Network.bridge('br0').dhcp(),
    mounts: [
      { volume, path: '/a' },
      { volume: 'v', path: '/b', readOnly: true, guestUid: 1000, guestGid: 1000 },
    ],
  });
  const builder: MachineBuilder = Machine.builder('x');
  builder.memory(2).memory('2GB').memory(2n);
  await SystemDisk.open('base');
  await Snapshot.open('s');
  await Snapshot.open(snapshot);
  await Volume.open('v');
  await Volume.open(volume);
  await Image.load('/a.tar', { tag: 'app', signal: AbortSignal.abort() });
  await Image.save(image, '/b.tar', { signal: AbortSignal.abort() });
  await Image.save('app:latest', '/b.tar');
  const pulled: Image = await Image.pull('docker.io/library/debian:12', {
    platform: 'linux/amd64',
    signal: AbortSignal.abort(),
  });
  pulled.tags.length.toFixed();
  await Image.inspect(image);
  await Image.inspect('sha256:abc');
  await Image.tag(image, 'web');
  await Image.remove(image);
  await Image.remove('app');
  const images: readonly Image[] = await Image.list();
  const sizes: bigint = (await Image.prune()).reclaimedBytes;
  const built: BuiltImage = await Image.from(image)
    .run('make')
    .run(['make', 'install'])
    .env({ MODE: 'release' })
    .workdir('/srv')
    .copy('dist', '/srv/dist')
    .build('app:1', {
      context: '.',
      ignore: ['*.log'],
      network: 'egress',
      cache: false,
      timeoutMs: 60_000,
      signal: AbortSignal.abort(),
    });
  const viaFile: Image = await Image.dockerfile('./Dockerfile', { context: '.' }).build('app:2');
  [
    built.network.length,
    built.cachedSteps,
    built.totalSteps,
    built.digest,
    viaFile,
  ].length.toFixed();
  // @ts-expect-error a built image is read-only
  built.cachedSteps = 0;
  [images, sizes].length.toFixed();
  await machine.restart();
  await machine.restart({ startTimeoutMs: 1000, signal: AbortSignal.abort() });
  const content: Uint8Array = await machine.files.read('/etc/hostname', { maxBytes: 64 });
  const stored: { readonly sizeBytes: number } = await machine.files.write('/a', 'text', {
    mode: 0o600,
  });
  await machine.files.write('/a', new Uint8Array(1));
  await machine.files.upload('/tmp/a', '/a', { mode: 0o644 });
  [content, stored].length.toFixed();
  [asValue, asType, MachineConfigError].length.toFixed();
  // A reference of the wrong kind is a MachineConfigError, more precisely an InvalidReferenceError.
  const invalid: MachineConfigError = new InvalidReferenceError('source', 'x');
  // Handles carry the host-issued id.
  const ids: [string, string] = [volume.id, snapshot.id];
  [invalid, ids].length.toFixed();
}

export async function rejected(): Promise<void> {
  // @ts-expect-error file data is bytes or a string
  await machine.files.write('/a', 1);
  // @ts-expect-error a file read has a byte bound, not a mode
  await machine.files.read('/a', { mode: 0o600 });
  const files = machine.files;
  // @ts-expect-error files cannot be replaced
  machine.files = files;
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
  // @ts-expect-error a Volume is not a Snapshot
  await Snapshot.open(volume);
  // @ts-expect-error a Snapshot is not a Volume
  await Volume.open(snapshot);
  // @ts-expect-error memory is a size, not an object
  Machine.builder().memory({});
  // @ts-expect-error memory is a size, not an object
  await Machine.start('base', { memory: {} });
  // @ts-expect-error a mount takes a Volume or its name
  await Machine.start('base', { mounts: [{ volume: disk, path: '/a' }] });
  // @ts-expect-error a volume mode is shared or copy
  await Machine.fork(machine, { volumeMode: 'both' });
  // @ts-expect-error volume options are an object, not a size
  await Volume.create('v', 64);
  // @ts-expect-error a SystemDisk is not an Image
  await Image.inspect(disk);
  // @ts-expect-error a Snapshot is not an Image
  await Image.remove(snapshot);
  // @ts-expect-error a Volume is not an Image
  await Image.tag(volume, 'x');
  // @ts-expect-error a Machine is not an Image
  await Image.save(machine, '/x.tar');
  // @ts-expect-error a Machine is not an Image
  await Machine.start({ image: machine });
  // @ts-expect-error a Machine is not an Image
  Machine.builder().image(machine);
  // @ts-expect-error a SystemDisk is not an Image
  Machine.builder().image(disk);
  // @ts-expect-error an image reference is a string
  await Machine.start({ image: 5 });
  // @ts-expect-error imageDigest is read-only
  machine.imageDigest = 'sha256:x';
  // @ts-expect-error an Image is not a Snapshot
  await Machine.restore(image);
  // @ts-expect-error an Image is not a Volume
  await Volume.remove(image);
  // @ts-expect-error an Image is not a boot disk for the builder
  Machine.builder().system(image);
  // @ts-expect-error a path is a string
  await Image.load(5);
  // @ts-expect-error a tag is a string
  await Image.load('/a.tar', { tag: 5 });
  // @ts-expect-error a reference is a string
  await Image.pull(5);
  // @ts-expect-error a pull has no credential option
  await Image.pull('alpine', { password: 'x' });
  // @ts-expect-error a platform is a string
  await Image.pull('alpine', { platform: 5 });
  // @ts-expect-error a build starts from a plan: Image.from or Image.dockerfile
  await Image.build('alpine');
  // @ts-expect-error a build base is an Image or a string
  Image.from(machine);
  // @ts-expect-error a command is a string or an array of strings
  Image.from('alpine').run(5);
  // @ts-expect-error environment values are strings
  Image.from('alpine').env({ A: 1 });
  // @ts-expect-error a build has no pull option
  await Image.from('alpine').build('t', { pull: true });
  // @ts-expect-error the timeout is a number
  await Image.from('alpine').build('t', { timeoutMs: '5' });
  // @ts-expect-error a Dockerfile plan takes no steps
  Image.dockerfile('/d/Dockerfile').run('x');
}

export async function networks(): Promise<void> {
  await Machine.start('base', { network: 'dhcp' });
  await Machine.start('base', { network: Network.nat() });
  await Machine.start('base', {
    network: Network.bridge().static({
      address: '10.0.0.5/24',
      gateway: '10.0.0.1',
      dns: ['9.9.9.9'],
    }),
  });
}

export async function diskSnapshots() {
  await Machine.start({ snapshot });
  await Machine.start({ snapshot: 'ready' }, { cpus: 2 });
  await Machine.builder('m').snapshot('ready').start();
  const all: readonly Snapshot[] = await Snapshot.list();
  return all;
}
