import { Link } from "react-router";
import { MachineArt } from "../../features/docs/art";
import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Arrow, Chapter } from "../../features/docs/parts";

export const meta = () => docMeta("/docs");

const example = `import { Machine } from 'nestlet';

await using vm = await Machine.start({ image: 'alpine' });
const result = await vm.exec(['uname', '-s']);
const text = new TextDecoder().decode(result.stdout);
console.log(text); // Linux`;

export default function Introduction() {
  return (
    <>
      <section className="relative mt-6 overflow-hidden rounded-2xl bg-dusk p-7 text-fog sm:p-[42px] md:min-h-[404px]">
        <MachineArt className="pointer-events-none mx-auto mb-6 w-full max-w-[420px] md:absolute md:top-[3px] md:right-[30px] md:mb-0 md:w-[48%] md:max-w-[510px]" />
        <div className="relative md:max-w-[46%]">
          <div className="doc-tag text-mint">Nestlet &nbsp;/&nbsp; Developer manual</div>
          <h1 className="doc-title mt-7 mb-4">
            A machine
            <br />
            for one task.
          </h1>
          <p className="mb-6 max-w-[415px] text-ice">
            Run a command in a disposable Linux microVM with its own kernel. When the command ends,
            the machine and everything it wrote are deleted.
          </p>
          <Link
            to="/docs/first-machine"
            viewTransition
            className="inline-flex items-center gap-6 rounded-lg bg-phosphor px-[18px] py-[13px] text-[15px] font-[550] text-shadow hover:bg-mint"
          >
            Open quickstart
            <Arrow />
          </Link>
        </div>
      </section>

      <section className="mt-10 grid gap-12 2xl:grid-cols-2">
        <div>
          <h2 className="mb-[18px] text-[22px] font-[540] tracking-[-0.035em]">
            Choose your starting point
          </h2>
          <Chapter to="/docs/installation" number="02" title="Installation">
            Install the CLI and run nestlet daemon install --user.
          </Chapter>
          <Chapter to="/docs/first-machine" number="03" title="Your first machine">
            Open a shell in Alpine with one command.
          </Chapter>
          <Chapter to="/docs/how-it-works" number="04" title="How Nestlet works">
            Where a machine's files go, and what is left when it ends.
          </Chapter>
        </div>
        <div className="doc-aside min-w-0">
          <h2 className="mb-[18px] text-[22px] font-[540] tracking-[-0.035em]">Inside a machine</h2>
          <CodeBlock lang="TypeScript" label="example.mts" code={example} />
          <p className="text-sm text-smoke">
            Needs <code>npm install nestlet</code> and a completed <code>nestlet daemon install --user</code>. The
            first run pulls Alpine from Docker Hub.
          </p>
        </div>
      </section>

      <section className="mt-10 grid gap-12 lg:grid-cols-2">
        <div>
          <h2 className="mb-[18px] text-[22px] font-[540] tracking-[-0.035em]">Put it to work</h2>
          <Chapter to="/docs/web-server" number="05" title="Run a web server">
            Reach a server in a machine from your computer.
          </Chapter>
        </div>
        <div>
          <h2 className="mb-[18px] text-[22px] font-[540] tracking-[-0.035em]">Look up a method</h2>
          <Chapter to="/docs/reference/machine-exec" number="06" title="machine.exec()">
            Run a command and read its output and exit status.
          </Chapter>
        </div>
      </section>
    </>
  );
}
