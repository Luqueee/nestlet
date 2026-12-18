import type { Subprocess } from 'bun';

type Stdio = 'inherit' | 'pipe' | 'ignore' | number;
export interface ExecOptions {
  env?: Record<string, string | undefined>; // merged over Bun.env; undefined unsets
  cwd?: string;
  stdin?: 'inherit' | 'ignore' | Blob;
  stdout?: Stdio;
  stderr?: Stdio;
}
export interface ExecResult {
  status: number;
  stdout: string;
  stderr: string;
}

const signals: Record<string, number> = {
  SIGHUP: 1,
  SIGINT: 2,
  SIGQUIT: 3,
  SIGABRT: 6,
  SIGKILL: 9,
  SIGSEGV: 11,
  SIGPIPE: 13,
  SIGALRM: 14,
  SIGTERM: 15,
};
let current: Subprocess | undefined;

// Runs a command to completion. A command that cannot start reports 127, like a shell.
export async function exec(cmd: string[], o: ExecOptions = {}): Promise<ExecResult> {
  const env: Record<string, string> = {};
  for (const [k, v] of Object.entries({ ...Bun.env, ...o.env })) if (v !== undefined) env[k] = v;
  let proc: Subprocess;
  try {
    proc = Bun.spawn(cmd, {
      env,
      cwd: o.cwd,
      stdin: o.stdin ?? 'inherit',
      stdout: o.stdout ?? 'inherit',
      stderr: o.stderr ?? 'inherit',
    });
  } catch (error) {
    console.error(`${cmd[0]}: ${(error as Error).message}`);
    return { status: 127, stdout: '', stderr: '' };
  }
  current = proc;
  const text = (s: unknown) =>
    s instanceof ReadableStream ? new Response(s).text() : Promise.resolve('');
  const [stdout, stderr] = await Promise.all([text(proc.stdout), text(proc.stderr), proc.exited]);
  current = undefined;
  const status = proc.exitCode ?? 128 + (signals[proc.signalCode ?? ''] ?? 0);
  return { status, stdout, stderr };
}

// A command's stdout as `$(cmd)` gives it (trailing newlines removed); `$(cmd 2>&1)` with merge.
export async function output(cmd: string[], o: ExecOptions = {}, merge = false): Promise<string> {
  const r = await exec(cmd, { ...o, stdout: 'pipe', stderr: merge ? 'pipe' : o.stderr });
  return (r.stdout + r.stderr).replace(/\n+$/, '');
}

export function killCurrent(signal: 'SIGTERM' | 'SIGKILL' = 'SIGTERM'): void {
  current?.kill(signal);
}

// Exit like a shell does on SIGINT and SIGTERM (130, 143) after stopping the running command.
export function onInterrupt(message: () => string, cleanup: () => void = () => {}): void {
  for (const [signal, code] of [
    ['SIGINT', 130],
    ['SIGTERM', 143],
  ] as const) {
    process.on(signal, () => {
      killCurrent();
      cleanup();
      console.error(message());
      process.exit(code);
    });
  }
}

// Prints `==> step`, runs it and, on failure, reports the step and exits with the command's status.
export class Steps {
  step = 'prerequisites';
  constructor(
    private failed: (step: string, status: number) => string,
    interrupted?: (step: string) => string,
  ) {
    if (interrupted) onInterrupt(() => interrupted(this.step));
  }
  begin(step: string): void {
    this.step = step;
    console.log(`==> ${step}`);
  }
  async run(step: string, cmd: string[], o?: ExecOptions): Promise<void> {
    this.begin(step);
    const { status } = await exec(cmd, o);
    if (status) this.die(status);
  }
  die(status: number): never {
    console.error(this.failed(this.step, status));
    process.exit(status);
  }
}
