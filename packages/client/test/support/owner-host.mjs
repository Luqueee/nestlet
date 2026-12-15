import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import { Machines } from '../../dist/generated/machines_pb.js';
import { Fail, statusOf } from './fail.mjs';

/** @import { MessageInitShape, MessageShape } from '@bufbuild/protobuf' */
/** @import { Handlers, Requests } from './machines-host.mjs' */

/**
 * An owner stream of the fake host, open until the client cancels it or a test ends it. `own`
 * of the handlers answers with the first message.
 * @typedef {{ machineId: string, open: boolean, send: (reply: MessageInitShape<typeof Machines.method.own.output>) => void, end: (error?: Fail) => void }} Owner
 */

/**
 * `Own`: the first message at once, then the stream stays open.
 * @param {Handlers['own']} handler
 * @param {Requests['own']} requests
 * @param {Owner[]} owners
 */
function ownerEntry(handler, requests, owners) {
  const method = Machines.method.own;
  const definition = {
    path: `/${Machines.typeName}/${method.name}`,
    requestStream: false,
    responseStream: true,
    requestSerialize: (/** @type {MessageShape<typeof method.input>} */ v) =>
      Buffer.from(toBinary(method.input, v)),
    requestDeserialize: (/** @type {Buffer} */ b) => fromBinary(method.input, b),
    responseSerialize: (/** @type {MessageShape<typeof method.output>} */ v) =>
      Buffer.from(toBinary(method.output, v)),
    responseDeserialize: (/** @type {Buffer} */ b) => fromBinary(method.output, b),
  };
  /** @param {import('@grpc/grpc-js').ServerWritableStream<MessageShape<typeof method.input>, MessageShape<typeof method.output>>} call */
  const implementation = (call) => {
    requests.push(call.request);
    /** @type {Owner} */
    const owner = {
      machineId: call.request.machineId,
      open: true,
      send: (reply) => void call.write(create(method.output, reply)),
      end: (error) => (error ? call.emit('error', statusOf(error)) : call.end()),
    };
    const closed = () => {
      owner.open = false;
    };
    call.on('cancelled', closed);
    call.on('close', closed);
    owners.push(owner);
    try {
      owner.send(handler(call.request));
    } catch (error) {
      if (!(error instanceof Fail)) throw error;
      owner.end(error);
    }
  };
  return { definition, implementation };
}

/**
 * `extra` service methods of the fake host, with `Own` added.
 * @param {Handlers['own']} handler
 * @param {Requests['own']} requests
 * @param {Owner[]} owners
 * @param {{ definitions: Record<string, object>, implementations: Record<string, Function> }} extra
 */
export function withOwner(handler, requests, owners, extra) {
  const own = ownerEntry(handler, requests, owners);
  return {
    definitions: { ...extra.definitions, Own: own.definition },
    implementations: { ...extra.implementations, Own: own.implementation },
  };
}
