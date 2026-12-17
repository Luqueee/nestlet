import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createMachineGrpcClient } from '../../dist/grpc.js';
import { opened, processHost, received } from '../support/process-host.mjs';

await test('generated client uses a Unix socket for unary and bidirectional calls', async () => {
  const host = await processHost();
  let release;
  try {
    const client = createMachineGrpcClient(host.socket);
    assert.equal((await client.negotiateCapabilities({})).machineProcess, true);

    async function* input() {
      yield {
        message: { case: 'start', value: { machineId: 'm-1', argv: ['/bin/cat'], stdin: true } },
      };
      yield { message: { case: 'stdin', value: new TextEncoder().encode('hello') } };
      yield { message: { case: 'eof', value: true } };
      await new Promise((resolve) => {
        release = resolve;
      });
    }

    const output = client.runMachineProcess(input())[Symbol.asyncIterator]();
    const first = output.next();
    const session = await opened(host.sessions);
    const sent = await received(session, 3);
    assert.deepEqual(
      sent.map((message) => message.case),
      ['start', 'stdin', 'eof'],
    );
    assert.ok(sent[1].value instanceof Uint8Array);
    assert.equal(new TextDecoder().decode(sent[1].value), 'hello');
    session.reply({ case: 'stdout', value: new TextEncoder().encode('hello') });
    /** @type {unknown} */
    const data = (await first).value.message.value;
    assert.ok(data instanceof Uint8Array);
    assert.equal(new TextDecoder().decode(data), 'hello');
    const last = output.next();
    session.reply({ case: 'exit', value: { outcome: { case: 'code', value: 0 } } });
    assert.equal((await last).value.message.value.outcome.value, 0);
    release?.();
    session.end();
    assert.equal((await output.next()).done, true);
  } finally {
    release?.();
    await host.close();
  }
});
