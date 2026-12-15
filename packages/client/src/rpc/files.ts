import type { MessageInitShape } from '@bufbuild/protobuf';
import { toFileWriteResult } from '../facade/machines_wire';
import { Machines, type WriteFileChunkSchema } from '../generated/machines_pb';
import type { MachinesApi } from './connection';
import type { Streams } from './streams';

// The host bounds the transfer itself; this only keeps the call from hanging.
const transferMs = 600_000;

async function* parts(
  header: { machineId: string; path: string; mode: number },
  chunks: AsyncIterable<Uint8Array>,
): AsyncGenerator<MessageInitShape<typeof WriteFileChunkSchema>> {
  yield { part: { case: 'header', value: header } };
  for await (const data of chunks) yield { part: { case: 'data', value: data } };
}

export function fileApi(streams: Streams): Pick<MachinesApi, 'readFile' | 'writeFile'> {
  const { method } = Machines;
  return {
    async readFile(machineId, path, maxBytes, signal) {
      const chunks: Uint8Array[] = [];
      let size = 0;
      for await (const { data } of streams.download(
        method.readFile,
        { machineId, path, maxBytes: BigInt(maxBytes) },
        signal,
        transferMs,
      )) {
        chunks.push(data);
        size += data.length;
      }
      const bytes = new Uint8Array(size);
      let at = 0;
      for (const chunk of chunks) {
        bytes.set(chunk, at);
        at += chunk.length;
      }
      return bytes;
    },
    async writeFile(header, chunks, signal) {
      const reply = await streams.upload(
        method.writeFile,
        parts(header, chunks),
        signal,
        transferMs,
      );
      return toFileWriteResult(reply);
    },
  };
}
