import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineConfigError, Network } from '../../../dist/index.js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, wire } from '../../support/machines-host.mjs';
import { archive, imageHost, imageMachineHandlers } from '../../support/images-host.mjs';

const endpoint = { address: '127.0.0.1', port: 40123, guestTcpPort: 8080 };
const running = (/** @type {string} */ id, /** @type {string} */ name) => ({
  ...wire(id, MachineState.RUNNING, name),
  forward: endpoint,
});
const negotiate = (/** @type {object} */ caps) => () => ({
  systemDisks: true,
  natNetwork: true,
  tcpForward: true,
  bridgeNetwork: true,
  bridges: ['br0'],
  images: true,
  hostId: 'host-a',
  ...caps,
});
const builder = (/** @type {Awaited<ReturnType<typeof fakeHost>>} */ host) =>
  host.client.machines.builder().system('base');

await test('a forward reaches the wire with NAT and the endpoint is observable while running', async () => {
  let stopped = false;
  const host = await fakeHost({
    negotiate: negotiate({}),
    start: (r) => running('m-1', r.name),
    inspect: (r) => (stopped ? wire(r.machineId, MachineState.STOPPED) : running(r.machineId, '')),
    stop: (r) => {
      stopped = true;
      return wire(r.machineId, MachineState.STOPPED);
    },
    restart: (r) => {
      stopped = false;
      return running(r.machineId, '');
    },
  });
  try {
    const machine = await builder(host).network(Network.nat()).forward(8080).start();
    const [request] = host.requests.start;
    assert.equal(request?.guestTcpPort, 8080);
    assert.ok(request?.nat);
    assert.deepEqual(machine.forward, { address: '127.0.0.1', port: 40123, guestPort: 8080 });
    await machine.refresh();
    assert.deepEqual(machine.forward, { address: '127.0.0.1', port: 40123, guestPort: 8080 });
    // The endpoint never outlives the running state the host reported.
    await machine.stop();
    assert.equal(machine.forward, undefined);
    await machine.refresh();
    assert.equal(machine.forward, undefined);
    // A restarted machine reports the endpoint the host rebound.
    await machine.restart();
    assert.deepEqual(machine.forward, { address: '127.0.0.1', port: 40123, guestPort: 8080 });
  } finally {
    await host.close();
  }
});

await test('a machine started without a forward has no endpoint and sends no port', async () => {
  const host = await fakeHost({ negotiate: negotiate({}) });
  try {
    const machine = await builder(host).network(Network.nat()).forward(0).start();
    assert.equal(host.requests.start[0]?.guestTcpPort, 0);
    assert.equal(machine.forward, undefined);
  } finally {
    await host.close();
  }
});

await test('a forward port that cannot be represented is refused locally before any request', async () => {
  const host = await fakeHost({ negotiate: negotiate({}) });
  try {
    for (const port of [2 ** 32, 1.5, -1, Number.NaN])
      assert.throws(() => builder(host).forward(port), MachineConfigError);
    assert.equal(host.requests.start.length, 0);
  } finally {
    await host.close();
  }
});

await test('the host rejects a port outside the TCP range', async () => {
  const host = await fakeHost({
    negotiate: negotiate({}),
    start: () => {
      throw new Fail(status.INVALID_ARGUMENT, 'secret host detail', 'invalid_argument');
    },
  });
  try {
    await assert.rejects(builder(host).network(Network.nat()).forward(65_536).start(), {
      reason: 'invalid_argument',
    });
    assert.equal(host.requests.start[0]?.guestTcpPort, 65_536);
  } finally {
    await host.close();
  }
});

await test('a forward without a NAT plan reaches the host, which refuses it with invalid_argument', async () => {
  const host = await fakeHost({
    negotiate: negotiate({}),
    start: () => {
      throw new Fail(status.INVALID_ARGUMENT, 'secret host detail', 'invalid_argument');
    },
  });
  try {
    for (const make of [
      () => builder(host).forward(80),
      () => builder(host).network(Network.bridge('br0').dhcp()).forward(80),
    ])
      await assert.rejects(make().start(), (e) => {
        assert.ok(!(e instanceof MachineConfigError));
        assert.equal(e.reason, 'invalid_argument');
        return true;
      });
    assert.equal(host.requests.start.length, 2);
    assert.equal(host.requests.start[0]?.guestTcpPort, 80);
  } finally {
    await host.close();
  }
});

await test('a host with NAT but without forwarding refuses the start with unsupported-capability from the host', async () => {
  const host = await fakeHost({
    negotiate: negotiate({ tcpForward: false }),
    start: (request) => {
      if (request.guestTcpPort !== 0)
        throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'unsupported_capability', {
          capability: 'tcp_forward',
        });
      return wire('m-1', MachineState.RUNNING);
    },
  });
  try {
    await assert.rejects(builder(host).network(Network.nat()).forward(80).start(), {
      kind: 'unsupported-capability',
      reason: 'unsupported_capability',
      metadata: { capability: 'tcp_forward' },
    });
    assert.equal(host.requests.start.length, 1);
    assert.equal(host.requests.start[0]?.guestTcpPort, 80);
    // NAT alone does not need the forward capability.
    await builder(host).network(Network.nat()).start();
    assert.equal(host.requests.start.length, 2);
  } finally {
    await host.close();
  }
});

await test('an image machine takes NAT and a forward but no bridge, and stays offline by default', async () => {
  const host = await imageHost(undefined, (catalog) => ({
    ...imageMachineHandlers(catalog),
    negotiate: negotiate({}),
  }));
  try {
    host.catalog.seed(archive(100), 'app:1');
    const { machines } = host.client;
    await machines.builder().image('app:1').start();
    await machines.builder().image('app:1').network(Network.nat()).forward(8080).start();
    const [plain, forwarded] = host.requests.start;
    assert.equal(plain?.nat, undefined);
    assert.equal(plain?.network, undefined);
    assert.equal(plain?.guestTcpPort, 0);
    assert.ok(forwarded?.nat);
    assert.equal(forwarded?.guestTcpPort, 8080);
    await assert.rejects(
      machines.builder().image('app:1').network(Network.bridge('br0').dhcp()).start(),
      (e) => e instanceof MachineConfigError && e.field === 'network',
    );
  } finally {
    await host.close();
  }
});

await test('a host without NAT refuses a forward for tcp_forward, as the host does, and NAT alone as before', async () => {
  const host = await fakeHost({
    negotiate: negotiate({ natNetwork: false, tcpForward: false }),
    start: (request) => {
      if (request.guestTcpPort === 0)
        throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'network_unavailable');
      throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'unsupported_capability', {
        capability: 'tcp_forward',
      });
    },
  });
  try {
    await assert.rejects(builder(host).network(Network.nat()).forward(80).start(), {
      kind: 'unsupported-capability',
      reason: 'unsupported_capability',
      metadata: { capability: 'tcp_forward' },
    });
    await assert.rejects(builder(host).network(Network.nat()).start(), (error) => {
      assert.equal(error.kind, 'network-unavailable');
      assert.deepEqual(error.metadata, {});
      return true;
    });
    assert.equal(host.requests.start.length, 2);
  } finally {
    await host.close();
  }
});
