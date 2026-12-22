import { Link } from "react-router";
import { MachineArt } from "../../features/docs/art";
import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Checklist, Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/first-machine");

export default function FirstMachine() {
  return (
    <>
      <PageHeader
        title="Your first machine"
        side={
          <div className="hidden h-[165px] w-[300px] shrink-0 overflow-hidden rounded-[14px] bg-dusk p-3 md:block">
            <MachineArt className="size-full" />
          </div>
        }
      >
        Open a shell in a new Alpine machine, check which kernel it runs, then exit and confirm the
        machine is gone.
      </PageHeader>
      <Lesson
        aside={
          <>
            <Checklist
              title="What you need"
              items={[
                <>
                  Nestlet installed and <code>nestlet daemon install --user</code> completed
                </>,
                "Internet access the first time you use an image",
              ]}
            />
            <Note title="No host answers?">
              If the CLI prints <code>no host answers at /run/user/1000/nestlet/host.sock</code>,
              the host service isn't installed or isn't running.{" "}
              <Link to="/docs/installation" viewTransition>
                Run setup again
              </Link>
              .
            </Note>
            <Note title="Other images">
              Pass an image and a command:{" "}
              <code>nestlet run python:3.13-alpine python3 --version</code> prints{" "}
              <code>Python 3.13.18</code>. In Nestlet 0.6.3 and earlier, <code>debian</code> and{" "}
              <code>ubuntu</code> fail with <code>machine failed to start</code>; Alpine-based
              images work.
            </Note>
          </>
        }
      >
        <h2>Open a shell in Alpine</h2>
        <p>
          <code>-it</code> connects your terminal to the machine. The first run pulls the Alpine
          image from Docker Hub; later runs start from the local copy.
        </p>
        <CodeBlock lang="Shell" label="Terminal" code="$ nestlet run --rm -it alpine /bin/sh" />
        <p>
          <code>--rm</code> deletes the machine when the command ends; without it, the machine keeps
          running until you delete it with <code>nestlet rm -f</code>. The machine has no network
          access unless you add <code>--network</code>, which needs the <code>passt</code> package
          on your computer.
        </p>

        <h2>Check the guest kernel</h2>
        <p>
          At the Alpine prompt, print the kernel name, then leave the shell. Exiting the shell
          deletes the machine and every file you changed in it.
        </p>
        <CodeBlock lang="Shell" label="Alpine guest" code={"/ # uname -s\nLinux\n/ # exit"} />

        <h2>Confirm the machine is gone</h2>
        <p>
          Back on your computer, list the machines on the host. Your Alpine machine is gone, so only
          the header line is left.
        </p>
        <CodeBlock
          lang="Shell"
          label="Terminal"
          code={
            "$ nestlet ps\nNAME                 STATUS         IMAGE                    UPTIME       RESOURCES"
          }
        />
      </Lesson>
    </>
  );
}
