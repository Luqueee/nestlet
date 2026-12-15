import { create, toBinary } from '@bufbuild/protobuf';
import { anyPack } from '@bufbuild/protobuf/wkt';
import { Metadata } from '@grpc/grpc-js';
import { ErrorInfoSchema } from '../../dist/generated/google/rpc/error_details_pb.js';
import { StatusSchema } from '../../dist/generated/google/rpc/status_pb.js';

/** @import { StatusObject } from '@grpc/grpc-js' */

/**
 * A failure the fake host answers with; the message is host detail the client must not expose.
 * The client derives its error kind from `reason` (the lowercase name of an `ErrorReason`) and
 * `metadata` alone, as it does from a real host's `google.rpc.ErrorInfo`.
 */
export class Fail extends Error {
  /**
   * @param {StatusObject['code']} code
   * @param {string} [message]
   * @param {string} [reason]
   * @param {Record<string, string>} [metadata]
   */
  constructor(code, message = 'secret host detail', reason, metadata = {}) {
    super(message);
    this.code = code;
    this.reason = reason;
    this.metadata = metadata;
  }
}

/**
 * The status a fake host answers a failure with: its code, its message and, when it has a
 * reason, the `ErrorInfo` in `grpc-status-details-bin`, where a real host puts it.
 * @param {{ code: number, message: string, reason?: string | undefined, metadata?: Record<string, string> | undefined }} failure
 */
export function statusOf({ code, message, reason, metadata = {} }) {
  const trailers = new Metadata();
  if (reason !== undefined) {
    const info = create(ErrorInfoSchema, { reason, domain: 'nestlet.dev', metadata });
    const details = create(StatusSchema, { code, details: [anyPack(ErrorInfoSchema, info)] });
    trailers.set('grpc-status-details-bin', Buffer.from(toBinary(StatusSchema, details)));
  }
  return { code, details: message, metadata: trailers };
}
