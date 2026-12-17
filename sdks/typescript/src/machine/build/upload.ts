import type { MessageInitShape } from '@bufbuild/protobuf';
import type { BuiltImage } from '../../facade/build';
import { toBuiltImage } from '../../facade/build_wire';
import type { BuildEntrySchema, BuildHeaderSchema } from '../../generated/build_pb';
import { MachinesService } from '../../generated/machines_pb';
import { mapped } from '../errors';
import type { Transport } from '../transport';

type Part =
  | { readonly case: 'entry'; readonly value: MessageInitShape<typeof BuildEntrySchema> }
  | { readonly case: 'data'; readonly value: Uint8Array };

async function* framedParts<H, P>(header: H, parts: AsyncIterable<P>) {
  yield { part: { case: 'header' as const, value: header } };
  for await (const part of parts) yield { part };
}

/** The wire half of an image build: the context goes up as one stream. */
export function buildOperations(t: Transport) {
  return {
    /** Sends the build header, then the context entries and file data; the build runs on the host. */
    async uploadBuild(
      request: MessageInitShape<typeof BuildHeaderSchema>,
      parts: AsyncIterable<Part>,
      signal: AbortSignal,
    ): Promise<BuiltImage> {
      return mapped('buildImage', async () =>
        toBuiltImage(
          await (
            await t.machines()
          ).upload(
            MachinesService.method.buildImage,
            framedParts(request, parts),
            signal,
            (request.timeoutMs || 3600000) + 120000,
          ),
        ),
      );
    },
  };
}
