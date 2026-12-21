import { Link } from "react-router";
import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Checklist, Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/web-server");

const server = `import { Machine, Network } from 'nestlet';
import { createInterface } from 'node:readline/promises';

await using machine = await Machine.start(
  { image: 'python:3.13-alpine' },
  { network: Network.nat(), forward: 8080 },
);
await machine.spawn(['python3', '-m', 'http.server', '8080', '--bind', '0.0.0.0']);
console.log(\`Serving on http://127.0.0.1:\${machine.forward!.port}/\`);

const input = createInterface({ input: process.stdin, output: process.stdout });
try {
  await input.question('Press Enter to stop. ');
} finally {
  input.close();
}`;

export default function WebServer() {
  return (
    <>
      <PageHeader title="Run a web server">
        Start Python's built-in HTTP server in a machine from a Node script, and open it from your
        computer through a forwarded port.
      </PageHeader>
      <Lesson
        aside={
          <>
            <Checklist
              title="Before you start"
              items={[
                <>
                  Node 24 or later, for <code>await using</code>
                </>,
                <>
                  SDK 0.4 with host 0.2. The{" "}
                  <a href="https://github.com/Luqueee/nestlet/blob/main/docs/development/README.md#versioning">
                    compatibility table
                  </a>{" "}
                  lists the pairs checked together.
                </>,
                <>
                  Nestlet installed and <code>nestlet daemon install --user</code> completed
                </>,
                <>
                  <code>"nat": true</code> in <code>~/.config/nestlet/host.json</code>
                </>,
              ]}
            />
            <Note title="Its own host">
              <code>Machine.start</code> starts a private host for your script, so the machine
              doesn't appear in <code>nestlet ps</code>. The private host reads the same{" "}
              <code>host.json</code>. To use the shared host instead, set{" "}
              <code>NESTLET_SOCKET</code> to <code>/run/user/1000/nestlet/host.sock</code>, with
              your user ID.
            </Note>
            <Note title="unsupported-capability?">
              <code>Machine start failed: unsupported-capability</code> means NAT is off. Check{" "}
              <code>"nat": true</code> in <code>host.json</code>.
            </Note>
            <Note title="Network access">
              The forwarded port listens on <code>127.0.0.1</code> only. NAT also lets the machine
              open outbound connections, including to your local network.
            </Note>
          </>
        }
      >
        <h2>Turn on networking</h2>
        <p>
          Forwarding a port needs user-mode NAT, which is off by default. If you haven't turned it
          on yet, add this file as described in{" "}
          <Link to="/docs/installation" viewTransition>
            Installation
          </Link>
          .
        </p>
        <CodeBlock lang="JSON" label="~/.config/nestlet/host.json" code={'{\n  "nat": true\n}'} />

        <h2>Write the script</h2>
        <p>In a new directory, install the SDK from npm.</p>
        <CodeBlock lang="Shell" label="Terminal 1" code="$ npm install nestlet" />
        <p>
          npm 11 may warn that <code>protobufjs</code> has an install script it didn't run. You can
          ignore it: the SDK doesn't need that script.
        </p>
        <p>
          Save this as <code>server.mts</code>. Node 24 runs <code>.mts</code> files directly,
          without a build step or a <code>package.json</code> setting.
        </p>
        <CodeBlock lang="TypeScript" label="server.mts" code={server} />
        <p>
          <code>Machine.start</code> boots a <code>python:3.13-alpine</code> machine with NAT and
          asks for guest port 8080 to be forwarded to a free port on <code>127.0.0.1</code>.{" "}
          <code>machine.forward</code> holds that port; it is only set when you ask for a forward,
          hence the <code>!</code>. <code>spawn</code> starts the server and returns without waiting
          for it to exit. The prompt keeps the script, and so the machine, alive until you press
          Enter.
        </p>

        <h2>Start the server</h2>
        <p>Run the script and leave this terminal open. The first run pulls the image.</p>
        <CodeBlock
          lang="Shell"
          label="Terminal 1"
          code={"$ node server.mts\nServing on http://127.0.0.1:37015/\nPress Enter to stop."}
        />
        <p>
          The port after <code>127.0.0.1:</code> changes on every run.
        </p>

        <h2>Open it from your computer</h2>
        <p>
          In a second terminal, request the address the script printed, with your port in place of{" "}
          <code>PORT</code>. Python takes a few seconds to start listening, so let curl retry.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal 2"
          code={`$ curl -sS --retry 10 --retry-all-errors http://127.0.0.1:PORT/
curl: (56) Recv failure: Connection reset by peer
curl: (56) Recv failure: Connection reset by peer
<!DOCTYPE HTML>
<html lang="en">
…`}
        />
        <p>
          The resets come before the server is listening: the port is forwarded as soon as the
          machine starts. Once Python is up, curl prints its directory listing.
        </p>
        <p>
          If the resets never stop, check that the server binds to <code>0.0.0.0</code>. A server
          that listens only on the guest's <code>127.0.0.1</code> can't be reached through the
          forward.
        </p>

        <h2>Stop the server</h2>
        <p>
          Press Enter in the first terminal. When the script ends, <code>await using</code> destroys
          the machine, and the SDK stops the private host and closes the port. Ctrl-C cleans up the
          same way.
        </p>
      </Lesson>
    </>
  );
}
