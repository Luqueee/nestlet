import { Link } from "react-router";
import { LifecycleArt } from "../../features/docs/art";
import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/how-it-works");

export default function HowItWorks() {
  return (
    <>
      <PageHeader title="How Nestlet works">
        Follow one <code>nestlet run --rm</code> from your terminal into a machine and back, and see
        why a file written in one machine never shows up in the next.
      </PageHeader>
      <figure className="mt-8 overflow-x-auto rounded-2xl bg-dusk">
        <div className="min-w-[720px]">
          <LifecycleArt />
        </div>
      </figure>
      <Lesson
        aside={
          <>
            <Note title="Without --rm">
              A plain <code>nestlet run</code> leaves the machine running when the command ends.{" "}
              <code>nestlet ps</code> lists it and <code>nestlet rm -f</code> deletes it. In the
              SDK, <code>stop()</code> powers a machine off and keeps its disk;{" "}
              <code>destroy()</code>, or the end of an <code>await using</code> block, deletes it.
            </Note>
            <Note title="Booted is not ready">
              A machine can run commands before a server inside it accepts connections.{" "}
              <Link to="/docs/web-server" viewTransition>
                Run a web server
              </Link>{" "}
              shows what that looks like from your computer.
            </Note>
          </>
        }
      >
        <h2>Who runs the command?</h2>
        <p>
          The CLI sends your command to the host over a Unix socket. If the host isn't running,
          systemd starts it on that first connection, using the user service{" "}
          <code>nestlet daemon install --user</code> installed. The host boots a machine with QEMU
          and waits for Nestlet's agent, a small program that runs inside every guest and carries
          out commands for the host. The agent runs yours and streams the output back to your
          terminal.
        </p>
        <p>
          On a Mac, launchd starts the host when you log in, and machines boot with Apple's
          Virtualization.framework instead of QEMU. On Windows, the host starts when you sign in,
          the CLI reaches it over a named pipe, and QEMU boots machines with the Windows Hypervisor
          Platform.
        </p>

        <h2>Where the files go</h2>
        <p>
          The host keeps images in a local catalog and pulls from Docker Hub the first time you name
          one. Each machine boots from a disk made from that image, and everything the machine
          writes goes to its own overlay. Two machines from the same image never see each other's
          changes.
        </p>
        <p>
          When a <code>--rm</code> command ends, the host deletes the machine and its overlay. The
          image stays.
        </p>

        <h2>Try it: leave a file behind</h2>
        <p>
          The first command writes a file in one machine and reads it back. The second starts a new
          machine from the same image and looks for that file.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={`$ nestlet run --rm alpine /bin/sh -c 'echo hello > /tmp/nestlet-note && cat /tmp/nestlet-note'
hello
$ nestlet run --rm alpine /bin/sh -c 'test ! -e /tmp/nestlet-note && echo clean'
clean`}
        />
        <p>
          The second machine prints <code>clean</code>: the file went away with the first machine's
          overlay.
        </p>
      </Lesson>
    </>
  );
}
