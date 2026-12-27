import test from 'node:test';
import assert from 'node:assert/strict';
import { hostConnector } from '../../../dist/host/index.js';
import { localMachines } from '../../../dist/machine/local.js';
import { fakeHost, kind } from '../../support/machines-host.mjs';
import { volumeHandlers } from '../../support/volumes-host.mjs';

await test('the default runtime stays open while a volume is registered', async () => {
  const host = await fakeHost(volumeHandlers());
  const connect = hostConnector({ socketPath: host.socket });
  const runtime = { connections: 0, closes: 0 };
  const machines = () =>
    localMachines(async (signal) => {
      runtime.connections++;
      const connection = await connect(signal);
      return {
        ...connection,
        close: async () => {
          runtime.closes++;
          await connection.close();
        },
      };
    });
  try {
    await host.client.machines.createVolume('taken');
    await assert.rejects(machines().createVolume('taken'), kind('already-exists'));
    assert.deepEqual(runtime, { connections: 1, closes: 1 }, 'a failed create holds nothing');

    await machines().createVolume('a');
    await machines().createVolume('b');
    await machines().openVolume('a');
    const machine = await machines()
      .builder()
      .system('disk')
      .cpus(1)
      .memoryMiB(1)
      .mount('a', '/data')
      .start();
    await assert.rejects(machines().removeVolume('a'), kind('volume-in-use'));
    await machine.destroy();
    await machines().removeVolume('a');
    await machines().openVolume('b');
    assert.deepEqual(runtime, { connections: 2, closes: 1 }, 'one runtime while a volume remains');

    await machines().removeVolume('b');
    assert.deepEqual(runtime, { connections: 2, closes: 2 }, 'closed after the last remove');
  } finally {
    await host.close();
  }
});
