import { createClient } from '@connectrpc/connect';
import { createGrpcTransport } from '@connectrpc/connect-node';
import { connect } from 'node:net';
import { MachinesService } from './generated/machines_pb';

export * from './generated/machines_pb';

/** A generated machines client connected to a local Nestlet host. */
export function createMachineGrpcClient(socketPath: string) {
  return createClient(
    MachinesService,
    createGrpcTransport({
      baseUrl: 'http://localhost',
      nodeOptions: { createConnection: () => connect(socketPath) },
    }),
  );
}
