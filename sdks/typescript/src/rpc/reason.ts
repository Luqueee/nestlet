import { fromBinary } from '@bufbuild/protobuf';
import { anyIs, anyUnpack } from '@bufbuild/protobuf/wkt';
import type { Metadata } from '@grpc/grpc-js';
import { ErrorInfoSchema } from '../generated/google/rpc/error_details_pb';
import { StatusSchema } from '../generated/google/rpc/status_pb';
import { HostRpcError } from './connection';

/** The failure of a call: its code, the host's text and the `ErrorInfo` of `grpc-status-details-bin`. */
export function hostRpcError(error: {
  code: number;
  details?: string;
  metadata?: Metadata;
}): HostRpcError {
  const detail = error.details ?? '';
  // A host that attaches no ErrorInfo (or garbage) gives the generic kind of its gRPC code.
  try {
    const bytes = error.metadata?.get('grpc-status-details-bin')[0];
    if (Buffer.isBuffer(bytes)) {
      const info = fromBinary(StatusSchema, bytes).details.find((any) =>
        anyIs(any, ErrorInfoSchema),
      );
      const unpacked = info && anyUnpack(info, ErrorInfoSchema);
      if (unpacked) {
        return new HostRpcError(error.code, detail, unpacked.reason, { ...unpacked.metadata });
      }
    }
  } catch {
    // Undecodable details are no details.
  }
  return new HostRpcError(error.code, detail);
}
