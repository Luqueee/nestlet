import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { InvalidReferenceError, MachineConfigError } from '../../../dist/index.js';
import { dockerfileOf, fromReference } from '../../../dist/machine/build/render.js';
import { dockerfilePlan, imagePlan } from '../../../dist/machine/build/plan.js';
import { buildHost, digest, hostId } from '../../support/build-host.mjs';
import { field } from '../../support/machines-host.mjs';

/** Passes a value of the wrong type where the SDK expects another. @param {unknown} value */
const loose = (value) => value;

/** @param {(dir: string) => Promise<void>} body */
async function inDirectory(body) {
  const dir = await mkdtemp(join(tmpdir(), 'nestlet-plan-'));
  try {
    await body(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const handle = { kind: /** @type {const} */ ('image'), hostId, digest };

await test('a fluent plan becomes a Dockerfile in declaration order', () => {
  const text = dockerfileOf('debian:12', [
    { kind: 'run', command: 'apt-get update && apt-get install -y curl' },
    { kind: 'env', vars: { A: 'say "hi" $HOME \\ done', B: '' } },
    { kind: 'workdir', path: '/srv/app' },
    { kind: 'copy', source: 'my app/main.js', destination: '/srv/app/' },
    { kind: 'run', command: ['node', '-e', 'console.log("a b")'] },
    { kind: 'run', command: 'echo after' },
  ]);
  assert.equal(
    text,
    [
      'FROM debian:12',
      'RUN apt-get update && apt-get install -y curl',
      'ENV A="say \\"hi\\" \\$HOME \\\\ done"',
      'ENV B=""',
      'WORKDIR /srv/app',
      'COPY ["my app/main.js","/srv/app/"]',
      'RUN ["node","-e","console.log(\\"a b\\")"]',
      'RUN echo after',
      '',
    ].join('\n'),
  );
  assert.equal(dockerfileOf('x', []), 'FROM x\n');
});

await test('the base is a handle digest of this host or a string as given', () => {
  assert.equal(fromReference(handle, hostId), digest);
  assert.equal(fromReference('app:1', hostId), 'app:1');
  assert.equal(fromReference(digest, ''), digest);
  assert.throws(() => fromReference(handle, 'other-host'), field('base'));
  for (const bad of [undefined, 5, '', { kind: 'volume' }, null])
    assert.throws(() => fromReference(bad, hostId), InvalidReferenceError);
  assert.throws(() => fromReference('a b', hostId), field('base'));
  assert.throws(() => fromReference('a\nRUN x', hostId), field('base'));
});

await test('plans are immutable and send the Dockerfile and header', async () => {
  const host = await buildHost();
  try {
    const base = imagePlan(() => host.client.machines, handle);
    const withRun = base.run('make');
    base.env({ X: '1' });
    const built = await withRun.workdir('/w').build('app:1', {
      network: 'egress',
      cache: false,
      timeoutMs: 90_000,
    });
    const [sent] = host.builds;
    assert.deepEqual(sent?.header, {
      tag: 'app:1',
      dockerfile: `FROM ${digest}\nRUN make\nWORKDIR /w\n`,
      network: 'egress',
      noCache: true,
      timeoutMs: 90_000,
    });
    assert.equal(sent?.headerFirst, true);
    assert.equal(built.network, 'egress');
    await base.build('plain');
    assert.deepEqual(host.builds[1]?.header, {
      tag: 'plain',
      dockerfile: `FROM ${digest}\n`,
      network: '',
      noCache: false,
      timeoutMs: 0,
    });
  } finally {
    await host.close();
  }
});

await test('a plan names no host work until build', async () => {
  const host = await buildHost();
  try {
    imagePlan(() => host.client.machines, 'x')
      .run('a')
      .env({ A: 'b' })
      .copy('a', 'b');
    dockerfilePlan(() => host.client.machines, '/nonexistent/Dockerfile');
    assert.equal(host.requests.negotiate.length, 0);
    assert.equal(host.builds.length, 0);
  } finally {
    await host.close();
  }
});

/** @type {readonly (readonly [string, string, (plan: import('../../../dist/model/build.js').ImagePlan) => import('../../../dist/model/build.js').ImagePlan])[]} */
const badSteps = [
  ['run', 'empty string', (p) => p.run('')],
  ['run', 'blank string', (p) => p.run('  ')],
  ['run', 'line break', (p) => p.run('a\nRUN b')],
  ['run', 'empty array', (p) => p.run([])],
  ['run', 'non-string entry', (p) => p.run(loose(['a', 1]))],
  ['run', 'not a command', (p) => p.run(loose(5))],
  ['workdir', 'relative', (p) => p.workdir('srv')],
  ['workdir', 'empty', (p) => p.workdir('')],
  ['env', 'empty key', (p) => p.env({ '': 'x' })],
  ['env', 'key with =', (p) => p.env({ 'A=B': 'x' })],
  ['env', 'key with NUL', (p) => p.env({ 'A\0': 'x' })],
  ['env', 'key with newline', (p) => p.env({ 'A\nB': 'x' })],
  ['env', 'value with NUL', (p) => p.env({ A: 'x\0' })],
  ['env', 'value with newline', (p) => p.env({ A: 'x\ny' })],
  ['env', 'value not a string', (p) => p.env(loose({ A: 1 }))],
  ['env', 'not an object', (p) => p.env(loose(5))],
  ['copy', 'absolute source', (p) => p.copy('/etc/passwd', '/x')],
  ['copy', 'dotdot source', (p) => p.copy('../x', '/x')],
  ['copy', 'inner dotdot source', (p) => p.copy('a/../../x', '/x')],
  ['copy', 'empty source', (p) => p.copy('', '/x')],
  ['copy', 'empty destination', (p) => p.copy('a', '')],
];

await test('a step that cannot be valid is rejected before any build', async () => {
  const host = await buildHost();
  try {
    await inDirectory(async (dir) => {
      await writeFile(join(dir, 'a'), 'x');
      for (const [name, why, step] of badSteps) {
        const plan = step(imagePlan(() => host.client.machines, 'base'));
        await assert.rejects(plan.build('t', { context: dir }), field(name), why);
      }
    });
    assert.equal(host.builds.length, 0);
  } finally {
    await host.close();
  }
});

await test('a wrong or foreign base is rejected before any build', async () => {
  const host = await buildHost();
  try {
    for (const bad of [undefined, 5, '', { kind: 'volume' }])
      await assert.rejects(
        imagePlan(() => host.client.machines, bad).build('t'),
        InvalidReferenceError,
      );
    const foreign = { ...handle, hostId: 'elsewhere' };
    await assert.rejects(imagePlan(() => host.client.machines, foreign).build('t'), field('base'));
    assert.equal(host.builds.length, 0);
  } finally {
    await host.close();
  }
});

await test('copy needs a context whose files exist, are not links and are not ignored', async () => {
  const host = await buildHost();
  try {
    await inDirectory(async (dir) => {
      await mkdir(join(dir, 'ctx/real'), { recursive: true });
      await writeFile(join(dir, 'ctx/real/f'), 'x');
      await writeFile(join(dir, 'ctx/skipped.log'), 'x');
      await writeFile(join(dir, 'ctx/.dockerignore'), '*.log\n');
      await writeFile(join(dir, 'secret'), 'outside');
      await symlink(join(dir, 'ctx/real'), join(dir, 'ctx/viaLink'));
      await symlink(dir, join(dir, 'ctx/up'));
      const ctx = join(dir, 'ctx');
      const plan = (/** @type {string} */ source) =>
        imagePlan(() => host.client.machines, 'b').copy(source, '/x');
      await assert.rejects(plan('real/f').build('t'), field('context'));
      await assert.rejects(
        plan('real/f').build('t', { context: join(dir, 'none') }),
        field('context'),
      );
      for (const source of ['missing', 'skipped.log', 'viaLink/f', 'up/secret', 'real/f/more'])
        await assert.rejects(plan(source).build('t', { context: ctx }), field('copy'), source);
      await assert.rejects(
        plan('real').build('t', { context: ctx, ignore: ['real/'] }),
        field('copy'),
      );
      assert.equal(host.builds.length, 0);
      // A link at the last component is stored as a link, so it may be named.
      await plan('viaLink').build('t', { context: ctx });
      await plan('.').build('t', { context: ctx });
      assert.equal(host.builds.length, 2);
    });
  } finally {
    await host.close();
  }
});

await test('a Dockerfile plan sends the file text, the context default and the options', async () => {
  const host = await buildHost();
  try {
    await inDirectory(async (dir) => {
      await mkdir(join(dir, 'app'));
      await writeFile(join(dir, 'app/Dockerfile'), 'FROM base\nCOPY a /a\n');
      await writeFile(join(dir, 'app/a'), 'A');
      const path = join(dir, 'app/Dockerfile');
      const plan = dockerfilePlan(() => host.client.machines, path);
      const built = await plan.build('d:1', { network: 'egress' });
      assert.equal(host.builds[0]?.header?.dockerfile, 'FROM base\nCOPY a /a\n');
      assert.equal(host.builds[0]?.header?.network, 'egress');
      assert.ok(host.builds[0]?.tar.includes('Dockerfile'));
      assert.equal(built.tags[0], 'd:1');
      await mkdir(join(dir, 'other'));
      await dockerfilePlan(() => host.client.machines, path, { context: join(dir, 'other') }).build(
        'd:2',
      );
      assert.ok(!host.builds[1]?.tar.includes('Dockerfile'));
      await plan.build('d:3', { context: join(dir, 'app') });
      await symlink(path, join(dir, 'link'));
      for (const bad of [join(dir, 'link'), join(dir, 'app'), join(dir, 'missing'), '']) {
        const refused = dockerfilePlan(() => host.client.machines, bad).build('d:4');
        await assert.rejects(refused, field('path'), bad);
      }
      assert.equal(host.builds.length, 3);
    });
  } finally {
    await host.close();
  }
});

await test('a wrong-kind error is an InvalidReferenceError and a MachineConfigError', () => {
  assert.ok(new InvalidReferenceError('base', 'x') instanceof MachineConfigError);
});
