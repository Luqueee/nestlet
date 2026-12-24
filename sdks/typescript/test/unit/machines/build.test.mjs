import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmod, mkdir, mkdtemp, rm } from 'node:fs/promises';
import { symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { status } from '@grpc/grpc-js';
import * as root from '../../../dist/index.js';
import { MachineError } from '../../../dist/index.js';
import { Image } from '../../../dist/entry.js';
import { BuildEntryKind } from '../../../dist/generated/build_pb.js';
import { mapped } from '../../../dist/machine/errors.js';
import { HostRpcError } from '../../../dist/rpc/connection.js';
import { buildHost, digest, hostId, sentPlan } from '../../support/build-host.mjs';
import { Fail, field, kind } from '../../support/machines-host.mjs';

/** @param {(dir: string) => Promise<void>} body */
async function inDirectory(body) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-ctx-'));
  try {
    await body(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

/** @param {import('../../support/build-host.mjs').Entry[]} entries */
const listing = (entries) =>
  entries.map(({ path, kind: type, mode, size, linkTarget }) => {
    const letter = {
      [BuildEntryKind.FILE]: '-',
      [BuildEntryKind.DIRECTORY]: 'd',
      [BuildEntryKind.SYMLINK]: 'l',
    }[type];
    const suffix = type === BuildEntryKind.SYMLINK ? ` -> ${linkTarget}` : '';
    return `${letter}${mode.toString(8)} ${path}${suffix}${type === BuildEntryKind.FILE ? ` (${size})` : ''}`;
  });

/** @param {() => boolean} done */
async function until(done) {
  for (let i = 0; i < 200 && !done(); i++) await new Promise((r) => setTimeout(r, 25));
  assert.ok(done(), 'condition was not reached in time');
}

const dockerfile = 'FROM base\nCOPY . /app\n';

/** @param {string} dir */
async function fixture(dir) {
  const ctx = join(dir, 'ctx');
  const files = {
    'a.sh': ['#!/bin/sh\n', 0o755],
    'data/b.txt': ['B', 0o640],
    'keep.log': ['k', 0o644],
    'drop.log': ['d', 0o644],
    'node_modules/x.js': ['x', 0o644],
    'sub/skip.tmp': ['t', 0o644],
    'sub/only-root.txt': ['s', 0o644],
    'only-root.txt': ['r', 0o644],
    'deep/cache': ['c', 0o644],
    'deep/a/b/cache/x': ['x', 0o644],
    'deep/a/b/other': ['o', 0o644],
    '.dockerignore': ['*.log\n!keep.log\nnode_modules/\n# comment\n\n/only-root.txt\n', 0o644],
  };
  for (const [name, [text, mode]] of Object.entries(files)) {
    await mkdir(join(ctx, name, '..'), { recursive: true });
    await writeFile(join(ctx, name), text);
    await chmod(join(ctx, name), mode);
  }
  await writeFile(join(dir, 'outside.txt'), 'TOP-SECRET-OUTSIDE');
  await symlink('../outside.txt', join(ctx, 'link'));
  await symlink(dir, join(ctx, 'updir'));
  execFileSync('mkfifo', [join(ctx, 'pipe')]);
  return ctx;
}

const posixOnly =
  process.platform === 'win32' && 'POSIX modes and FIFOs; a Windows host refuses build';

await test(
  'the context entries are the local files, directories and links, unfiltered and in byte order',
  { skip: posixOnly },
  async () => {
    const host = await buildHost();
    try {
      await inDirectory(async (dir) => {
        const ctx = await fixture(dir);
        const options = { context: ctx, ignore: ['*.tmp', 'deep/**/cache'] };
        await host.client.machines.buildImage({ tag: 't:1', dockerfile, ...options });
        const [build] = host.builds;
        // Nothing is filtered here: the host applies the patterns. Links are never followed and
        // pipes are skipped.
        assert.deepEqual(listing(build?.entries ?? []), [
          '-644 .dockerignore (56)',
          '-755 a.sh (10)',
          'd755 data',
          '-640 data/b.txt (1)',
          'd755 deep',
          'd755 deep/a',
          'd755 deep/a/b',
          'd755 deep/a/b/cache',
          '-644 deep/a/b/cache/x (1)',
          '-644 deep/a/b/other (1)',
          '-644 deep/cache (1)',
          '-644 drop.log (1)',
          '-644 keep.log (1)',
          'l777 link -> ../outside.txt',
          'd755 node_modules',
          '-644 node_modules/x.js (1)',
          '-644 only-root.txt (1)',
          'd755 sub',
          '-644 sub/only-root.txt (1)',
          '-644 sub/skip.tmp (1)',
          `l777 updir -> ${dir}`,
        ]);
        const contents = (/** @type {string} */ path) =>
          build?.entries.find((entry) => entry.path === path)?.data.toString();
        assert.equal(contents('a.sh'), '#!/bin/sh\n');
        assert.ok(
          !build?.entries.some((entry) => entry.data.includes('TOP-SECRET-OUTSIDE')),
          'a link is never followed',
        );
        // The context's own .dockerignore comes first, then the caller's patterns, as lines.
        assert.deepEqual(build?.header?.ignore, [
          '*.log',
          '!keep.log',
          'node_modules/',
          '# comment',
          '',
          '/only-root.txt',
          '',
          '*.tmp',
          'deep/**/cache',
        ]);
        await host.client.machines.buildImage({ tag: 't:2', dockerfile, ...options });
        assert.deepEqual(
          listing(host.builds[1]?.entries ?? []),
          listing(build?.entries ?? []),
          'equal contexts give equal streams',
        );
      });
    } finally {
      await host.close();
    }
  },
);

await test('without a context, or for a plan without copy, no entry is sent', async () => {
  const host = await buildHost();
  try {
    await inDirectory(async (dir) => {
      await writeFile(join(dir, 'f'), 'x');
      await writeFile(join(dir, '.dockerignore'), 'f\n');
      await host.client.machines.buildImage({ tag: 't', dockerfile });
      await Image.from('x')
        .build('t', { context: dir })
        .catch(() => undefined);
      assert.deepEqual(
        host.builds.map(({ entries, header }) => [entries.length, header?.ignore]),
        [[0, []]],
      );
    });
  } finally {
    await host.close();
  }
});

await test('a context the host refuses as too large fails with its own status after streaming', async () => {
  const host = await buildHost({
    outcome: () => ({
      code: status.RESOURCE_EXHAUSTED,
      message: 'too large',
      reason: 'resource_exhausted',
    }),
  });
  try {
    await inDirectory(async (dir) => {
      await writeFile(join(dir, 'big'), Buffer.alloc(10_000));
      await assert.rejects(
        host.client.machines.buildImage({ tag: 't', dockerfile, context: dir }),
        kind('resource-exhausted'),
      );
      assert.equal(host.builds[0]?.entries[0]?.data.length, 10_000);
    });
  } finally {
    await host.close();
  }
});

await test('the data chunks are at most 1 MiB and follow the header', async () => {
  const host = await buildHost();
  try {
    await inDirectory(async (dir) => {
      await writeFile(join(dir, 'blob'), Buffer.alloc(3 * 1024 * 1024 + 7, 7));
      await host.client.machines.buildImage({ tag: 't', dockerfile, context: dir });
      const [build] = host.builds;
      assert.equal(build?.headerFirst, true);
      assert.ok((build?.sizes.length ?? 0) >= 4);
      assert.ok(build?.sizes.every((size) => size <= 1 << 20));
      assert.equal(build?.entries[0]?.size, BigInt(3 * 1024 * 1024 + 7));
      assert.equal(
        build?.sizes.reduce((a, b) => a + b, 0),
        3 * 1024 * 1024 + 7,
      );
    });
  } finally {
    await host.close();
  }
});

await test('negotiate reports the build capability', async () => {
  const host = await buildHost();
  try {
    const caps = await host.client.machines.negotiate();
    assert.equal(caps.build, true);
    assert.deepEqual(caps.buildNetworks, ['egress']);
    assert.equal(caps.maxContextBytes, 4 * 1024 * 1024);
  } finally {
    await host.close();
  }
});

await test('a host without builds is refused before anything is sent', async () => {
  const host = await buildHost(undefined, { build: false, buildNetworks: [], maxContextBytes: 0n });
  try {
    const refused = host.client.machines.buildImage({ tag: 't', dockerfile });
    await assert.rejects(refused, (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'unsupported-capability');
      assert.equal(error.operation, 'buildImage');
      assert.equal(error.detail, undefined);
      return true;
    });
    assert.equal(host.builds.length, 0);
  } finally {
    await host.close();
  }
});

await test('low-level options are checked before the host is asked to build', async () => {
  const host = await buildHost();
  try {
    const base = { tag: 't', dockerfile };
    /** @type {readonly (readonly [string, object])[]} */
    const bad = [
      ['tag', { tag: '' }],
      ['dockerfile', { dockerfile: '' }],
      ['network', { network: 'internet' }],
      ['network', { network: '' }],
      ['timeoutMs', { timeoutMs: 1.5 }],
      ['timeoutMs', { timeoutMs: 2 ** 32 }],
      ['cache', { cache: 'no' }],
      ['ignore', { ignore: 'a' }],
      ['context', { context: '/nonexistent/dir' }],
    ];
    for (const [name, extra] of bad)
      await assert.rejects(
        host.client.machines.buildImage({ ...base, ...extra }),
        field(name),
        JSON.stringify(extra),
      );
    assert.equal(host.builds.length, 0);
  } finally {
    await host.close();
  }
});

/** @type {readonly (readonly [number, string, string])[]} A reason's kind is its own name, with dashes. */
const statuses = [
  [status.FAILED_PRECONDITION, 'unsupported capability: build', 'unsupported_capability'],
  [status.FAILED_PRECONDITION, 'something else', 'failed_precondition'],
  [status.ABORTED, 'step 2: RUN make\nexit status 2\nboom', 'build_failed'],
  [status.INVALID_ARGUMENT, 'line 3: unsupported instruction ADD', 'invalid_argument'],
  [
    status.INVALID_ARGUMENT,
    'copy source ../x does not exist in the build context',
    'build_context_invalid',
  ],
  [status.NOT_FOUND, 'base image not found: nope', 'not_found'],
  [status.DEADLINE_EXCEEDED, 'build timed out', 'deadline_exceeded'],
  [status.RESOURCE_EXHAUSTED, 'context too large', 'resource_exhausted'],
];

await test('every host status maps to its kind and exposes the host text as detail', async () => {
  /** @type {{ code: number, message: string, reason: string } | undefined} */
  let next;
  const host = await buildHost({ outcome: () => next });
  try {
    for (const [code, message, reason] of statuses) {
      const expected = reason.replaceAll('_', '-');
      next = { code, message, reason };
      await assert.rejects(host.client.machines.buildImage({ tag: 't', dockerfile }), (error) => {
        assert.ok(error instanceof MachineError);
        assert.equal(error.kind, expected);
        assert.equal(error.detail, message);
        assert.equal(error.code, code);
        return true;
      });
    }
  } finally {
    await host.close();
  }
});

await test('detail is bounded and keeps only newline and tab among control characters', async () => {
  const text = `a\x1b[31mred\x00\tb\nc\r${'x'.repeat(100_000)}`;
  await assert.rejects(
    mapped('buildImage', async () => {
      throw new HostRpcError(status.ABORTED, text);
    }),
    (error) => {
      assert.ok(error instanceof MachineError);
      assert.ok(error.detail?.startsWith('a\ufffd[31mred\ufffd\tb\nc\ufffdx'));
      assert.equal(error.detail?.length, 64 * 1024);
      return true;
    },
  );
});

await test('other operations never expose host text', async () => {
  const host = await buildHost(
    undefined,
    {},
    {
      openDisk: () => {
        throw new Fail(status.NOT_FOUND, 'secret host detail');
      },
    },
  );
  try {
    await assert.rejects(host.client.machines.openDisk('d'), (error) => {
      assert.ok(error instanceof MachineError);
      assert.equal(error.kind, 'not-found');
      assert.equal(error.detail, undefined);
      assert.ok(!error.message.includes('secret'));
      return true;
    });
  } finally {
    await host.close();
  }
});

await test('aborting mid-upload cancels the call', async () => {
  const controller = new AbortController();
  const host = await buildHost({ onChunk: (count) => count === 1 && controller.abort() });
  try {
    await inDirectory(async (dir) => {
      await writeFile(join(dir, 'blob'), Buffer.alloc(3 * 1024 * 1024 + 7, 7));
      const run = host.client.machines.buildImage({
        tag: 't',
        dockerfile,
        context: dir,
        signal: controller.signal,
      });
      await assert.rejects(run, (error) => error instanceof Error && error.name === 'AbortError');
      await until(() => host.builds[0]?.cancelled === true);
      assert.equal(host.builds[0]?.completed, false);
      const early = host.client.machines.buildImage({
        tag: 't',
        dockerfile,
        signal: AbortSignal.abort(),
      });
      await assert.rejects(early, (error) => error instanceof Error && error.name === 'AbortError');
      assert.equal(host.builds.length, 1);
    });
  } finally {
    await host.close();
  }
});

await test('the result is a frozen image handle with the build report', async () => {
  const host = await buildHost();
  try {
    const built = await host.client.machines.buildImage({ tag: 'app:1', dockerfile });
    assert.deepEqual(built, {
      kind: 'image',
      hostId,
      digest,
      tags: ['app:1'],
      sizeBytes: 12_345n,
      createdAt: new Date(1_700_000_000_000),
      os: 'linux',
      architecture: 'amd64',
      network: 'none',
      cachedSteps: 1,
      totalSteps: 3,
    });
    assert.ok(Object.isFrozen(built));
  } finally {
    await host.close();
  }
});

await test('the root statics follow NESTLET_SOCKET', async () => {
  assert.equal(root.Image, Image);
  assert.equal(typeof Image.from, 'function');
  assert.equal(typeof Image.dockerfile, 'function');
  const host = await buildHost();
  const saved = process.env.NESTLET_SOCKET;
  try {
    process.env.NESTLET_SOCKET = '';
    const plan = Image.from('base').run('true');
    await assert.rejects(plan.build('t'), field('NESTLET_SOCKET'));
    process.env.NESTLET_SOCKET = host.socket;
    const built = await plan.build('web:1', { network: 'egress' });
    assert.equal(built.network, 'egress');
    assert.equal(host.builds[0]?.header?.source.case, 'plan');
    assert.deepEqual(sentPlan(host.builds[0]), { base: 'base', steps: [['run', 'shell', 'true']] });
  } finally {
    if (saved === undefined) delete process.env.NESTLET_SOCKET;
    else process.env.NESTLET_SOCKET = saved;
    await host.close();
  }
});
