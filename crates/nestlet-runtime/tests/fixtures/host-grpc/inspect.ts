import assert from 'node:assert/strict';
import { connect } from 'node:http2';
import { connect as connectSocket } from 'node:net';
import { fileURLToPath } from 'node:url';

const [, , socket, workspaceId] = process.argv;
const protoDir = fileURLToPath(new URL('../../../../../api/', import.meta.url));
const descriptor = process.env.PROTOC ?? 'protoc';

function transcode(mode: string, type: string, input: Buffer): Buffer {
  const result = Bun.spawnSync({
    cmd: [descriptor, `-I${protoDir}`, `--${mode}=nestlet.host.v1.${type}`, 'nestlet/host/v1/workspaces.proto'],
    stdin: input,
  });
  assert.equal(result.exitCode, 0, result.stderr.toString());
  return result.stdout;
}

const message = transcode('encode', 'GetWorkspaceRequest', Buffer.from(`workspace_id: "${workspaceId}"`));
const session = connect('http://localhost', { createConnection: () => connectSocket(socket) });
const deadline = setTimeout(() => session.destroy(new Error('Inspect timed out')), 5000);
try {
  const { promise, resolve, reject } = Promise.withResolvers<Buffer>();
  session.once('error', reject);
  const request = session.request({
    ':method': 'POST',
    ':path': '/nestlet.host.v1.WorkspacesService/GetWorkspace',
    'content-type': 'application/grpc',
    te: 'trailers',
  });
  let headers: Record<string, unknown> = {};
  let trailers: Record<string, unknown> = {};
  const chunks: Buffer[] = [];
  request.on('response', (value) => { headers = value; });
  request.on('trailers', (value) => { trailers = value; });
  request.on('data', (chunk) => chunks.push(chunk));
  request.once('error', reject);
  request.once('end', () => resolve(Buffer.concat(chunks)));
  const frame = Buffer.alloc(5 + message.length);
  frame.writeUInt32BE(message.length, 1);
  message.copy(frame, 5);
  request.end(frame);
  const body = await promise;
  assert.equal(headers[':status'], 200);
  assert.equal(trailers['grpc-status'], '0');
  assert.equal(body[0], 0);
  assert.equal(body.readUInt32BE(1), body.length - 5);
  const status = transcode('decode', 'Workspace', body.subarray(5)).toString();
  assert.ok(status.includes(`workspace_id: "${workspaceId}"`), status);
  assert.match(status, /state: WORKSPACE_STATE_RUNNING\b/);
  assert.match(status, /host: "127\.0\.0\.1"\s+port: 43210\b/);
} finally {
  clearTimeout(deadline);
  session.destroy();
}
