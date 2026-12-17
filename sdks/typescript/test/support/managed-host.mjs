import { appendFileSync, createReadStream, writeSync } from 'node:fs';
import { createConnection, createServer } from 'node:net';
import { fakeHost, wire } from './machines-host.mjs';
import { hostId, imageCatalog, maxArchiveBytes } from './images-host.mjs';
import { MachineState } from '../../dist/generated/machines_pb.js';

const log = (message) => appendFileSync(process.env.NESTLET_TEST_LOG, `${message}\n`);
if (process.env.NESTLET_TEST_BEHAVIOR === 'error') {
  writeSync(
    4,
    '{"status":"error","code":"config_missing","message":"profile missing","cleanup":"none"}\n',
  );
  process.exit(1);
}
let id = 0;
const host = await fakeHost(
  {
    negotiate: () => ({
      systemDisks: true,
      images: true,
      hostId,
      maxArchiveBytes,
      memoryCheckpoint: true,
    }),
    start: (request) => {
      if (request.image) log(`image:${request.image.reference}`);
      return wire(`m-${++id}`, MachineState.RUNNING, request.name);
    },
  },
  imageCatalog().extra,
);
const socket = process.argv.at(-1);
const proxy = createServer((client) => {
  const upstream = createConnection(host.socket);
  client.on('error', () => upstream.destroy());
  upstream.on('error', () => client.destroy());
  client.pipe(upstream).pipe(client);
});
await new Promise((resolve, reject) => {
  proxy.once('error', reject);
  proxy.listen(socket, resolve);
});
log('start');
writeSync(4, '{"status":"ready"}\n');
createReadStream('', { fd: 3 })
  .on('end', async () => {
    await host.close();
    log('stop');
    process.exit(process.env.NESTLET_TEST_BEHAVIOR === 'uncertain' ? 70 : 0);
  })
  .resume();
