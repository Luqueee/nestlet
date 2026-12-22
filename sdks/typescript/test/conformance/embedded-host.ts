import { once } from 'node:events';
import { existsSync } from 'node:fs';
import { mkdir, mkdtemp, readdir, rm, writeFile } from 'node:fs/promises';
import { createServer, type Server } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { NestletClient } from '../../dist/index.js';
import type { RunningHost } from './hosts.ts';

const keys = [
  'PATH',
  'HOME',
  'TMPDIR',
  'XDG_RUNTIME_DIR',
  'XDG_DATA_HOME',
  'XDG_STATE_HOME',
  'XDG_CACHE_HOME',
  'NESTLET_SOCKET',
  'NESTLET_CONFIG',
] as const;

type State = {
  dir: string;
  saved: Map<string, string | undefined>;
  server: Server;
  listening: boolean;
  connections: number;
};

function restore(state: State): void {
  for (const [key, value] of state.saved) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
}

async function closeServer(state: State): Promise<void> {
  if (!state.listening) return;
  await new Promise<void>((done, reject) => {
    state.server.close((error) => (error ? reject(error) : done()));
  });
  state.listening = false;
}

async function setup(state: State, oldDaemon: boolean): Promise<void> {
  const { dir } = state;
  for (const name of ['bin', 'home', 'tmp', 'runtime', 'data', 'state', 'cache'])
    await mkdir(join(dir, name));
  await mkdir(join(dir, 'runtime/nestlet'));
  if (oldDaemon) {
    const marker = join(dir, 'old-daemon-invoked');
    await writeFile(
      join(dir, 'bin/nestletd'),
      `#!/bin/sh\nprintf invoked > '${marker.replaceAll("'", "'\\''")}'\nexit 1\n`,
      { mode: 0o700 },
    );
    state.server.listen(join(dir, 'runtime/nestlet/host.sock'));
    await once(state.server, 'listening');
    state.listening = true;
  }
  Object.assign(process.env, {
    PATH: join(dir, 'bin'),
    HOME: join(dir, 'home'),
    TMPDIR: join(dir, 'tmp'),
    XDG_RUNTIME_DIR: join(dir, 'runtime'),
    XDG_DATA_HOME: join(dir, 'data'),
    XDG_STATE_HOME: join(dir, 'state'),
    XDG_CACHE_HOME: join(dir, 'cache'),
  });
  delete process.env.NESTLET_SOCKET;
  delete process.env.NESTLET_CONFIG;
}

async function stop(state: State): Promise<void> {
  const errors: Error[] = [];
  try {
    await closeServer(state);
    if (state.connections)
      errors.push(
        new Error(`embedded mode connected to the old daemon ${state.connections} time(s)`),
      );
    if (existsSync(join(state.dir, 'old-daemon-invoked')))
      errors.push(new Error('embedded mode launched nestletd'));
    for (const name of ['home', 'tmp', 'data', 'state', 'cache']) {
      const entries = await readdir(join(state.dir, name));
      if (entries.length)
        errors.push(
          new Error(`embedded runtime left persistent files in ${name}: ${entries.join(', ')}`),
        );
    }
  } catch (error) {
    errors.push(error instanceof Error ? error : new Error(String(error)));
  } finally {
    restore(state);
    await rm(state.dir, { recursive: true, force: true });
  }
  if (errors.length)
    throw new AggregateError(errors, errors.map((error) => error.message).join('; '));
}

export async function prepareSystemDisk(
  fixtures: readonly string[],
  kind: string,
  host: RunningHost,
  client: NestletClient,
): Promise<void> {
  const path = host.fixtures.system_disk_image;
  if (kind !== 'embedded' || !fixtures.includes('system_disk') || !path) return;
  const disk = await client.machines.importSystemDisk({
    path,
    id: 'conformance-base',
    role: 'system',
  });
  host.fixtures.system_disk = disk.id;
}

// A socket and binary emulate an old installation; embedded execution must ignore both.
export async function startEmbedded(options: { oldDaemon?: boolean } = {}): Promise<RunningHost> {
  const archive = process.env.NESTLET_OCI_ARCHIVE;
  const state: State = {
    dir: await mkdtemp(join(tmpdir(), 'nc-embedded-')),
    saved: new Map(keys.map((key) => [key, process.env[key]])),
    server: createServer(),
    listening: false,
    connections: 0,
  };
  state.server.on('connection', (socket) => {
    state.connections++;
    socket.destroy();
  });
  try {
    await setup(state, options.oldDaemon !== false);
  } catch (error) {
    restore(state);
    try {
      await closeServer(state);
    } finally {
      await rm(state.dir, { recursive: true, force: true });
    }
    throw error;
  }
  return {
    socket: '',
    fixtures: { oci_archive: archive, system_disk_image: process.env.NESTLET_TEST_SYSTEM_DISK },
    stop: () => stop(state),
    restart: async () => {
      throw new Error('an embedded runtime cannot be restarted as a persistent external host');
    },
  };
}
