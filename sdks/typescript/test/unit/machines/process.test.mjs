import test from 'node:test';
import assert from 'node:assert/strict';
import { status } from '@grpc/grpc-js';
import { MachineConfigError } from '../../../dist/index.js';
import { kind } from '../../support/machines-host.mjs';
import { opened, processHost, received } from '../../support/process-host.mjs';

const text = (/** @type {AsyncIterable<Uint8Array>} */ stream) =>
  (async () => {
    let out = '';
    for await (const chunk of stream) out += new TextDecoder().decode(chunk);
    return out;
  })();
/** The message as plain data, without the protobuf type names. @returns {unknown} */
const plain = (/** @type {unknown} */ value) => {
  /** @type {unknown} */
  const copy = JSON.parse(
    JSON.stringify(value),
    (/** @type {string} */ key, /** @type {unknown} */ item) =>
      key === '$typeName' ? undefined : item,
  );
  return copy;
};
const cancelled = async (/** @type {{ cancelled: boolean }} */ session) => {
  for (let i = 0; i < 100 && !session.cancelled; i++) await new Promise((r) => setTimeout(r, 10));
  return session.cancelled;
};
/** @param {{ case?: string, value?: any }} m @returns {[string | undefined, number | boolean]} */
const shape = (m) => [m.case, m.value === true ? true : Number(m.value.length)];
const started = { case: 'started', value: true };
const exit = (/** @type {number} */ code) => ({
  case: 'exit',
  value: { outcome: { case: 'code', value: code } },
});

await test('spawn sends the start, relays output and input, and settles with the exit', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['/bin/cat', 'x'], {
      env: { A: 'b' },
      cwd: '/tmp',
      user: 'app:web',
      stdin: true,
    });
    const session = await opened(host.sessions);
    assert.deepEqual(plain(await received(session, 1)), [
      {
        case: 'start',
        value: {
          machineId: 'm-1',
          argv: ['/bin/cat', 'x'],
          env: [{ key: 'A', value: 'b' }],
          cwd: '/tmp',
          user: 'app:web',
          stdin: true,
        },
      },
    ]);
    session.reply(started);
    const process = await pending;
    assert.ok(process.stdin);
    const out = text(process.stdout);
    const err = text(process.stderr);
    session.reply({ case: 'stdout', value: Buffer.from('he') });
    session.reply({ case: 'stdout', value: Buffer.from('llo') });
    session.reply({ case: 'stderr', value: Buffer.from('oops') });

    // A message over the host's limit is split.
    await process.stdin.write(Buffer.alloc(1024 * 1024 + 5, 1));
    await process.stdin.write('end');
    await process.stdin.end();
    const sent = await received(session, 5);
    assert.deepEqual(sent.slice(1).map(shape), [
      ['stdin', 1024 * 1024],
      ['stdin', 5],
      ['stdin', 3],
      ['eof', true],
    ]);
    session.reply(exit(7));
    assert.deepEqual(await process.exited, { code: 7, signal: undefined });
    assert.equal(await out, 'hello');
    assert.equal(await err, 'oops');
    // Once it has ended nothing more can be sent.
    await assert.rejects(process.stdin.write('late'), kind('failed-precondition'));
  } finally {
    await host.close();
  }
});

await test('a signal exit, a terminal and its resizes', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['sh'], { terminal: { rows: 24, cols: 80 } });
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    assert.equal(process.stdin, undefined);
    await process.resize({ rows: 30, cols: 100 });
    const sent = await received(session, 2);
    assert.equal(sent[0].value.terminal.rows, 24);
    assert.deepEqual(plain(sent[1]), { case: 'resize', value: { rows: 30, cols: 100 } });
    await assert.rejects(process.resize({ rows: 0, cols: 1 }), MachineConfigError);
    session.reply({ case: 'exit', value: { outcome: { case: 'signal', value: 9 } } });
    assert.deepEqual(await process.exited, { code: undefined, signal: 9 });
  } finally {
    await host.close();
  }
});

await test('a process without a terminal refuses resizes', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['sh']);
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    await assert.rejects(process.resize({ rows: 1, cols: 1 }), MachineConfigError);
    process.kill();
    await assert.rejects(process.exited, /process killed/);
  } finally {
    await host.close();
  }
});

await test('kill cancels the stream so that the guest kills the process', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['sleep', '100']);
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    process.kill();
    await assert.rejects(process.exited, /process killed/);
    assert.ok(await cancelled(session));
    assert.equal(await text(process.stdout), '');
  } finally {
    await host.close();
  }
});

await test('an aborting signal ends the process and disposing kills it', async () => {
  const host = await processHost();
  try {
    const controller = new AbortController();
    const pending = host.machine.spawn(['a'], { signal: controller.signal });
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    controller.abort(new Error('stop it'));
    await assert.rejects(process.exited, /stop it/);

    const second = host.machine.spawn(['b']);
    const other = await opened(host.sessions, 1);
    other.reply(started);
    const disposable = await second;
    await disposable[Symbol.asyncDispose]();
    assert.ok(await cancelled(other));
  } finally {
    await host.close();
  }
});

await test('the host ending a process abnormally rejects exited with its structured failure', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['a']);
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    session.fail({
      code: status.ABORTED,
      message: 'secret host text',
      reason: 'aborted',
    });
    await assert.rejects(process.exited, (error) => {
      assert.equal(error.code, status.ABORTED);
      assert.equal(error.reason, 'aborted');
      assert.ok(!error.message.includes('secret'));
      return true;
    });
    // A stream that ends without an exit is a lost process.
    const next = host.machine.spawn(['b']);
    const other = await opened(host.sessions, 1);
    other.reply(started);
    const lost = await next;
    other.end();
    await assert.rejects(lost.exited, kind('unavailable'));
  } finally {
    await host.close();
  }
});

await test('a refused start rejects spawn with the host reason', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['a'], { user: 'nobody' });
    const session = await opened(host.sessions);
    session.fail({ code: status.INVALID_ARGUMENT, message: 'secret', reason: 'invalid_argument' });
    await assert.rejects(pending, kind('invalid-argument'));
    const second = host.machine.spawn(['a']);
    const other = await opened(host.sessions, 1);
    other.fail({
      code: status.FAILED_PRECONDITION,
      message: 'x',
      reason: 'unsupported_capability',
    });
    await assert.rejects(second, kind('unsupported-capability'));
  } finally {
    await host.close();
  }
});

await test('a host without the capability is refused before anything is sent', async () => {
  const host = await processHost({ machineProcess: false });
  try {
    await assert.rejects(host.machine.spawn(['a']), kind('unsupported-capability'));
    assert.equal(host.sessions.length, 0);
  } finally {
    await host.close();
  }
});

await test('invalid input never reaches the host', async () => {
  const host = await processHost();
  try {
    /** @type {{ argv: string[], options?: object }[]} */
    const bad = [
      { argv: [] },
      { argv: [''] },
      { argv: ['a\0'] },
      { argv: ['a'], options: { env: { 'A=B': 'x' } } },
      { argv: ['a'], options: { env: { A: 'x\0' } } },
      { argv: ['a'], options: { cwd: 'relative' } },
      { argv: ['a'], options: { user: 'u'.repeat(257) } },
      { argv: ['a'], options: { terminal: { rows: 0, cols: 1 } } },
      { argv: ['a'], options: { terminal: { rows: 1.5, cols: 1 } } },
    ];
    for (const { argv, options } of bad)
      await assert.rejects(host.machine.spawn(argv, options), MachineConfigError);
    assert.equal(host.sessions.length, 0);
  } finally {
    await host.close();
  }
});

await test('a reader that is slow holds nothing but its own stream', async () => {
  const host = await processHost();
  try {
    const pending = host.machine.spawn(['yes']);
    const session = await opened(host.sessions);
    session.reply(started);
    const process = await pending;
    for (let i = 0; i < 40; i++) session.reply({ case: 'stdout', value: Buffer.alloc(65536, 97) });
    session.reply(exit(0));
    let total = 0;
    for await (const chunk of process.stdout) total += chunk.length;
    assert.equal(total, 40 * 65536);
    assert.deepEqual(await process.exited, { code: 0, signal: undefined });
  } finally {
    await host.close();
  }
});
