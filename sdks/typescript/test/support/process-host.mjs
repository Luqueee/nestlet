import { create } from '@bufbuild/protobuf';
import { MachineState, MachinesService } from '../../dist/generated/machines_pb.js';
import { fakeHost, statusOf, wire } from './machines-host.mjs';
import { definition } from './images-host.mjs';

/** @import { ServerDuplexStream } from '@grpc/grpc-js' */

const run = MachinesService.method.runMachineProcess;

/**
 * One RunMachineProcess call as the host sees it.
 * @typedef {{
 *   received: { case?: string, value?: any }[],
 *   cancelled: boolean,
 *   reply: (message: object) => void,
 *   fail: (failure: { code: number, message: string, reason: string }) => void,
 *   end: () => void,
 *   onMessage?: (message: { case?: string, value?: any }) => void,
 * }} Session
 */

/** A fake host with one running machine `m-1` that serves RunMachineProcess. */
export async function processHost(capabilities = {}) {
  /** @type {Session[]} */
  const sessions = [];
  const host = await fakeHost(
    {
      negotiate: () => ({ systemDisks: true, machineProcess: true, ...capabilities }),
      start: (r) => wire('m-1', MachineState.RUNNING, r.name),
    },
    {
      definitions: { RunMachineProcess: definition(run, true, true) },
      implementations: {
        RunMachineProcess: (/** @type {ServerDuplexStream<any, any>} */ call) => {
          /** @type {Session} */
          const session = {
            received: [],
            cancelled: false,
            reply: (message) => call.write(create(run.output, { message })),
            fail: (failure) => call.emit('error', statusOf(failure)),
            end: () => call.end(),
          };
          sessions.push(session);
          call.on('cancelled', () => {
            session.cancelled = true;
          });
          call.on('data', (/** @type {{ message: { case?: string, value?: any } }} */ request) => {
            session.received.push(request.message);
            session.onMessage?.(request.message);
          });
        },
      },
    },
  );
  const machine = await host.client.machines.builder().system('base').start();
  return { ...host, sessions, machine };
}

/** Resolves with the session once the client has opened it. */
export async function opened(/** @type {Session[]} */ sessions, index = 0) {
  for (let i = 0; i < 200 && !sessions[index]; i++) await new Promise((r) => setTimeout(r, 10));
  const session = sessions[index];
  if (!session) throw new Error('the client opened no process stream');
  return session;
}

/** Resolves once `session` has received `count` messages. */
export async function received(/** @type {Session} */ session, count) {
  for (let i = 0; i < 200 && session.received.length < count; i++)
    await new Promise((r) => setTimeout(r, 10));
  return session.received;
}
