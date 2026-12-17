import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineError, Network } from '../../../dist/index.js';
import { MachineState } from '../../../dist/generated/machines_pb.js';
import { Fail, fakeHost, field, kind } from '../../support/machines-host.mjs';

const negotiate = (/** @type {object} */ caps) => () => ({
  systemDisks: true,
  bridgeNetwork: true,
  bridges: ['br0'],
  defaultBridge: 'br0',
  natNetwork: true,
  liveDiskCapture: true,
  memoryCheckpoint: true,
  volumes: true,
  maxVolumeBytes: 1n << 30n,
  images: false,
  hostId: '',
  maxArchiveBytes: 0n,
  machineLeaseMs: 0,
  ...caps,
});

const staticOptions = { address: '192.168.50.10/24', gateway: '192.168.50.1', dns: ['9.9.9.9'] };

const builder = (/** @type {Awaited<ReturnType<typeof fakeHost>>} */ host) =>
  host.client.machines.builder().system('b');

await test('plans are frozen plain objects without a default addressing', () => {
  assert.deepEqual(Network.nat(), { kind: 'network-plan', mode: 'nat' });
  assert.deepEqual(Network.bridge().dhcp(), { kind: 'network-plan', mode: 'dhcp' });
  assert.deepEqual(Network.bridge('br0').static(staticOptions), {
    kind: 'network-plan',
    mode: 'static',
    bridge: 'br0',
    ...staticOptions,
  });
  assert.deepEqual(Network.bridge('br0').static({ ...staticOptions, dns: undefined }).dns, []);
  assert.ok(Object.isFrozen(Network.nat()));
  assert.ok(Object.isFrozen(Network.bridge('br0').static(staticOptions).dns));
  // @ts-expect-error there is no Network.dhcp(): the shorthand string covers the default bridge
  assert.equal(Network.dhcp, undefined);
});

await test('bridge plans and the shorthand reach the start wire', async () => {
  const host = await fakeHost();
  try {
    await builder(host).network(Network.bridge('br0').dhcp()).start();
    await builder(host).network('dhcp').start();
    await builder(host).network(Network.bridge().dhcp()).start();
    await builder(host).start();
    const [named, shorthand, unnamed, none] = host.requests.start;
    assert.ok(named && shorthand && unnamed && none);
    assert.deepEqual(
      [named, shorthand, unnamed].map((r) => [
        r.network?.bridge,
        r.network?.addressing.case,
        r.nat,
      ]),
      [
        ['br0', 'dhcp', undefined],
        ['', 'dhcp', undefined],
        ['', 'dhcp', undefined],
      ],
    );
    assert.equal(none.network, undefined);
    assert.equal(none.nat, undefined);
  } finally {
    await host.close();
  }
});

await test('static and NAT plans reach the start wire', async () => {
  const host = await fakeHost();
  try {
    await builder(host).network(Network.bridge('br0').static(staticOptions)).start();
    await builder(host).network(Network.nat()).start();
    const [fixed, nat] = host.requests.start;
    assert.ok(fixed && nat);
    const { addressing } = fixed.network ?? {};
    assert.equal(fixed.network?.bridge, 'br0');
    assert.equal(addressing?.case, 'staticIpv4');
    assert.deepEqual(
      addressing?.case === 'staticIpv4' && {
        address: addressing.value.address,
        gateway: addressing.value.gateway,
        dns: addressing.value.dns,
      },
      staticOptions,
    );
    assert.equal(nat.network, undefined);
    assert.ok(nat.nat);
  } finally {
    await host.close();
  }
});

await test('each plan reaches the fork wire', async () => {
  const host = await fakeHost();
  try {
    const source = await builder(host).start();
    await source.fork({ network: 'dhcp' });
    await source.fork({ network: Network.bridge('br0').static(staticOptions) });
    await source.fork({ network: Network.nat() });
    await source.fork();
    const [shorthand, fixed, nat, none] = host.requests.fork;
    assert.ok(shorthand && fixed && nat && none);
    assert.equal(shorthand.network?.bridge, '');
    assert.equal(shorthand.network?.addressing.case, 'dhcp');
    assert.equal(fixed.network?.addressing.case, 'staticIpv4');
    assert.equal(
      fixed.network?.addressing.case === 'staticIpv4' && fixed.network.addressing.value.address,
      '192.168.50.10/24',
    );
    assert.equal(nat.network, undefined);
    assert.ok(nat.nat);
    assert.equal(none.network, undefined);
    assert.equal(none.nat, undefined);
    await assert.rejects(source.fork({ network: { ...staticOptions } }), field('network'));
    assert.equal(host.requests.fork.length, 4);
  } finally {
    await host.close();
  }
});

await test('invalid plans never reach the host', async () => {
  const host = await fakeHost();
  try {
    const bad = [
      () => Network.bridge(''),
      () => Network.bridge('a'.repeat(16)),
      () => Network.bridge('br 0'),
      () => Network.bridge('br/0'),
      // @ts-expect-error not a name
      () => Network.bridge(7),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.10' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.10/0' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.10/31' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.10/24/1' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.10/x' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.256/24' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.050.10/24' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '::1/24' }),
      // network and broadcast addresses
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.0/24' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.255/24' }),
      () => Network.bridge('br0').static({ ...staticOptions, address: '192.168.50.4/30' }),
      () => Network.bridge('br0').static({ ...staticOptions, gateway: '192.168.51.1' }),
      () => Network.bridge('br0').static({ ...staticOptions, gateway: '192.168.50.10' }),
      () => Network.bridge('br0').static({ ...staticOptions, gateway: 'gw' }),
      () =>
        Network.bridge('br0').static({
          ...staticOptions,
          dns: ['1.1.1.1', '8.8.8.8', '9.9.9.9', '4.4.4.4'],
        }),
      () => Network.bridge('br0').static({ ...staticOptions, dns: ['dns.example'] }),
      // @ts-expect-error not an array
      () => Network.bridge('br0').static({ ...staticOptions, dns: '1.1.1.1' }),
      // @ts-expect-error forged plans are checked again
      () => builder(host).network({ kind: 'network-plan', mode: 'static', bridge: 'br0' }),
      // @ts-expect-error forged plans are checked again
      () => builder(host).network({ kind: 'network-plan', mode: 'dhcp', bridge: '' }),
      // @ts-expect-error only 'dhcp' is a shorthand
      () => builder(host).network('nat'),
    ];
    for (const run of bad) assert.throws(run, field('network'));
    assert.equal(
      Network.bridge('br0').static({
        ...staticOptions,
        address: '192.168.50.5/30',
        gateway: '192.168.50.6',
      }).address,
      '192.168.50.5/30',
    );
    assert.deepEqual(host.order, []);
  } finally {
    await host.close();
  }
});

await test('the host refuses unsupported network plans on both start and fork', async () => {
  const host = await fakeHost({
    negotiate: negotiate({ natNetwork: false }),
    start: (r) => {
      if (r.nat)
        throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'network_unavailable');
      return { machineId: 'm-1', state: MachineState.RUNNING, name: r.name };
    },
    fork: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'network_unavailable');
    },
  });
  try {
    const source = await builder(host).network('dhcp').start();
    await assert.rejects(builder(host).network(Network.nat()).start(), kind('network-unavailable'));
    await assert.rejects(source.fork({ network: Network.nat() }), kind('network-unavailable'));
    assert.equal(host.requests.start.length, 2);
    assert.ok(host.requests.start[1]?.nat);
    assert.equal(host.requests.fork.length, 1);
    assert.ok(host.requests.fork[0]?.nat);
  } finally {
    await host.close();
  }
  const bridgeless = await fakeHost({
    negotiate: negotiate({ bridgeNetwork: false, bridges: [], defaultBridge: '' }),
    start: (r) => {
      if (!r.nat)
        throw new Fail(status.FAILED_PRECONDITION, 'secret host detail', 'network_unavailable');
      return { machineId: 'm-1', state: MachineState.RUNNING, name: r.name };
    },
  });
  try {
    await assert.rejects(builder(bridgeless).network('dhcp').start(), kind('network-unavailable'));
    await builder(bridgeless).network(Network.nat()).start();
    assert.equal(bridgeless.requests.start.length, 2);
    assert.equal((await bridgeless.client.machines.negotiate()).defaultBridge, undefined);
  } finally {
    await bridgeless.close();
  }
});

for (const [code, text, reason, expected] of [
  [
    status.FAILED_PRECONDITION,
    'no default bridge is configured',
    'network_unavailable',
    'network-unavailable',
  ],
  [
    status.FAILED_PRECONDITION,
    'nat network is not available',
    'network_unavailable',
    'network-unavailable',
  ],
  [
    status.FAILED_PRECONDITION,
    'cannot attach the network: /dev/net/tun unusable',
    'network_unavailable',
    'network-unavailable',
  ],
  [
    status.FAILED_PRECONDITION,
    'address already in use: 192.168.50.10/24 on br0',
    'address_in_use',
    'address-in-use',
  ],
  [
    status.INVALID_ARGUMENT,
    'bridge is not approved: br9',
    'bridge_not_approved',
    'bridge-not-approved',
  ],
  [
    status.INVALID_ARGUMENT,
    'invalid network: gateway is not on-link',
    'invalid_argument',
    'invalid-argument',
  ],
  [status.FAILED_PRECONDITION, 'something else', 'failed_precondition', 'failed-precondition'],
]) {
  await test(`reason ${reason} is ${expected} for start and fork`, async () => {
    let refuse = false;
    const host = await fakeHost({
      start: (r) => {
        if (refuse) throw new Fail(code, text, reason);
        return { machineId: 'm-1', state: MachineState.RUNNING, name: r.name };
      },
      fork: () => {
        throw new Fail(code, text, reason);
      },
    });
    try {
      const source = await builder(host).start();
      refuse = true;
      const failed = (/** @type {unknown} */ error) =>
        error instanceof MachineError && error.kind === expected && !error.message.includes(text);
      await assert.rejects(builder(host).network('dhcp').start(), failed);
      await assert.rejects(source.fork({ network: 'dhcp' }), failed);
    } finally {
      await host.close();
    }
  });
}

await test('host wording is not a contract: only the reason decides the kind', async () => {
  const host = await fakeHost({
    start: () => {
      // The refusal's old words under a plain reason, and with no reason at all (an old host).
      throw new Fail(
        status.FAILED_PRECONDITION,
        'address already in use: x on y',
        'failed_precondition',
      );
    },
    openDisk: () => {
      throw new Fail(status.FAILED_PRECONDITION, 'address already in use: x on y');
    },
  });
  try {
    await assert.rejects(builder(host).start(), kind('failed-precondition'));
    await assert.rejects(host.client.machines.openDisk('b'), kind('failed-precondition'));
  } finally {
    await host.close();
  }
});
