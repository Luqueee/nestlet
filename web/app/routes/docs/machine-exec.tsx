import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";

export const meta = () => docMeta("/docs/reference/machine-exec");

type Field = [name: string, type: string, text: string];

const options: Field[] = [
  [
    "timeoutMs",
    "number?",
    "Longest the command may run, in milliseconds. Default 60 000 (also for 0), at most 600 000.",
  ],
  [
    "maxOutputBytes",
    "number?",
    "Most bytes kept from each of stdout and stderr. Default 64 KiB (also for 0), at most 1 MiB.",
  ],
];

const result: Field[] = [
  ["stdout, stderr", "Uint8Array", "The bytes the command wrote, up to the output limit."],
  ["exitCode", "number?", "The exit status, set when the process exited on its own."],
  ["signal", "number?", "The signal number, set when a signal ended the process."],
  ["stdoutTruncated", "boolean", "true when stdout went over the limit and the rest was dropped."],
  ["stderrTruncated", "boolean", "The same for stderr."],
];

const h2 = "mb-[18px] text-[22px] font-[540] tracking-[-0.035em]";

function Fields({ rows }: { rows: Field[] }) {
  return (
    <dl className="border-t border-silver">
      {rows.map(([name, type, text]) => (
        <div
          key={name}
          className="grid gap-1 border-b border-stone-light py-3 sm:grid-cols-[188px_170px_1fr] sm:gap-0"
        >
          <dt className="font-mono text-sm font-medium">{name}</dt>
          <dd className="font-mono text-xs leading-5 text-teal">{type}</dd>
          <dd className="text-[15px]">{text}</dd>
        </div>
      ))}
    </dl>
  );
}

export default function MachineExec() {
  return (
    <>
      <section className="border-b border-silver pt-7 pb-8">
        <div className="doc-tag text-teal">Machine &nbsp;/&nbsp; Instance method</div>
        <h1 className="mt-5 font-mono text-[clamp(2.5rem,5vw,3.5rem)] leading-[1.1] font-medium tracking-[-0.075em]">
          machine.exec<span className="text-teal">()</span>
        </h1>
        <p className="mt-4 mb-6 text-lg text-smoke">
          Runs one command as root in a started machine and resolves with its output and exit
          status. Get the machine from <code>Machine.start</code>.
        </p>
        <div className="overflow-x-auto rounded-lg bg-fog px-[22px] py-[18px] font-mono whitespace-nowrap">
          exec(command, options?) : <span className="text-teal">Promise&lt;ExecResult&gt;</span>
        </div>
      </section>

      <section className="doc-aside mt-10 grid gap-12 lg:grid-cols-2">
        <div>
          <h2 className={h2}>Parameters</h2>
          <p>
            <code>command</code> &nbsp; readonly string[] | string
          </p>
          <p className="mt-3 mb-6 text-smoke">
            An array is the argument list, passed as is. A string runs through the guest's shell,
            which expands variables and wildcards: <code>'echo /etc/os-*'</code> prints{" "}
            <code>/etc/os-release</code>.
          </p>
          <p>
            <code>options</code> &nbsp; ExecOptions, optional
          </p>
        </div>
        <div className="min-w-0">
          <CodeBlock
            lang="TypeScript"
            label="Running machine"
            code={`const result = await machine.exec(
  ['uname', '-s'],
  { timeoutMs: 10_000 },
);

console.log(result.exitCode); // 0`}
          />
        </div>
      </section>

      <section className="mt-8">
        <Fields rows={options} />
      </section>

      <section className="mt-10">
        <h2 className={h2}>Returns</h2>
        <Fields rows={result} />
        <div className="mt-[22px] grid gap-2 border-t border-basalt pt-4 sm:grid-cols-[134px_1fr]">
          <div className="doc-tag text-basalt">Errors</div>
          <p className="text-[15px]">
            A nonzero exit or a signal resolves the promise. It rejects with{" "}
            <code className="font-mono text-sm">MachineError</code>, exported by{" "}
            <code className="font-mono text-sm">nestlet</code>, when the command runs past{" "}
            <code className="font-mono text-sm">timeoutMs</code> (
            <code className="font-mono text-sm">kind</code> is{" "}
            <code className="font-mono text-sm">deadline-exceeded</code>) or when the host or the
            connection to it fails.
          </p>
        </div>
      </section>

      <section className="doc-aside mt-10 grid gap-12 lg:grid-cols-2">
        <div>
          <h2 className={h2}>Check the exit status</h2>
          <p className="text-smoke">
            Because a failed command still resolves, read <code>exitCode</code> before you use the
            output. A process killed by a signal has no exit code, so fall back to{" "}
            <code>signal</code>. Decode the output with <code>TextDecoder</code> when the command
            writes text.
          </p>
          <p className="mt-[18px] text-smoke">
            Here <code>test</code> exits with 1 because the file is missing, so the script prints{" "}
            <code>1</code>.
          </p>
        </div>
        <div className="min-w-0">
          <CodeBlock
            lang="TypeScript"
            label="Running machine"
            code={`const r = await machine.exec([
  'test', '-f', '/missing',
]);
if (r.exitCode !== 0) {
  console.error(r.signal ?? r.exitCode);
}`}
          />
        </div>
      </section>
    </>
  );
}
