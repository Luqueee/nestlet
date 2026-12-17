import type { MessageInitShape } from '@bufbuild/protobuf';
import {
  MachinesService,
  type RunMachineProcessRequestSchema,
  type RunMachineProcessResponse,
} from '../generated/machines_pb';
import type { HostCapabilities } from '../facade/capabilities';
import type { Duplex } from '../rpc/call';
import type {
  MachineProcess,
  ProcessExit,
  ProcessInput,
  ProcessOptions,
  TerminalSize,
} from '../model/process';
import { MachineConfigError, MachineError, failedPrecondition, mapped } from './errors';
import type { Transport } from './transport';

/** Output queued for a reader before the call stops being read. */
const highWater = 1 << 20;
/** The host's limit of one input message. */
const maxStdin = 1 << 20;
const maxString = 16384;
const maxArgs = 1024;
const maxUser = 256;
const maxSize = 65535;
const unavailable = 14;

type Message = NonNullable<MessageInitShape<typeof RunMachineProcessRequestSchema>['message']>;
type Call = Duplex<
  typeof MachinesService.method.runMachineProcess.input,
  typeof MachinesService.method.runMachineProcess.output
>;

/** The machine a process runs in, and how to reach its host. */
export interface ProcessTarget {
  readonly transport: Transport;
  readonly id: string;
  readonly negotiate: () => Promise<HostCapabilities>;
}

/** Chunks of one output stream for whoever reads it. */
class Output implements AsyncIterable<Uint8Array> {
  readonly #chunks: Uint8Array[] = [];
  #bytes = 0;
  #done = false;
  #wake: (() => void) | undefined;
  #room: (() => void) | undefined;

  /** Resolves once the reader has caught up enough to take more. */
  push(chunk: Uint8Array): Promise<void> {
    this.#chunks.push(chunk);
    this.#bytes += chunk.length;
    this.#wake?.();
    if (this.#bytes < highWater) return Promise.resolve();
    const { promise, resolve } = Promise.withResolvers<void>();
    this.#room = resolve;
    return promise;
  }

  finish(): void {
    this.#done = true;
    this.#wake?.();
    this.#room?.();
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<Uint8Array> {
    for (;;) {
      const chunk = this.#chunks.shift();
      if (chunk !== undefined) {
        this.#bytes -= chunk.length;
        if (this.#bytes < highWater) this.#room?.();
        yield chunk;
      } else if (this.#done) return;
      else {
        const { promise, resolve } = Promise.withResolvers<void>();
        this.#wake = resolve;
        await promise;
      }
    }
  }
}

const clean = (value: unknown, limit: number): value is string =>
  typeof value === 'string' && value.length <= limit && !value.includes('\0');

function checkArgv(argv: readonly string[]): void {
  const shape = Array.isArray(argv) && argv.length > 0 && argv.length <= maxArgs && !!argv[0];
  if (!shape) {
    throw new MachineConfigError('argv', 'must be 1 to 1024 strings, the first not empty');
  }
  if (!argv.every((arg) => clean(arg, maxString))) {
    throw new MachineConfigError('argv', 'must hold strings without NUL');
  }
}

function checkEnv(env: Readonly<Record<string, string>>): void {
  for (const [key, value] of Object.entries(env)) {
    if (!key || key.includes('=') || !clean(key, maxString) || !clean(value, maxString)) {
      throw new MachineConfigError('env', 'needs keys without `=` and strings without NUL');
    }
  }
}

function checkSize({ rows, cols }: TerminalSize): void {
  for (const value of [rows, cols]) {
    if (!Number.isInteger(value) || value < 1 || value > maxSize) {
      throw new MachineConfigError('terminal', 'rows and cols must be integers from 1 to 65535');
    }
  }
}

function checkOptions(argv: readonly string[], options: ProcessOptions): void {
  checkArgv(argv);
  checkEnv(options.env ?? {});
  const { cwd, user, terminal } = options;
  if (cwd !== undefined && !(clean(cwd, maxString) && (cwd === '' || cwd.startsWith('/')))) {
    throw new MachineConfigError('cwd', 'must be an absolute path');
  }
  if (user !== undefined && !clean(user, maxUser)) {
    throw new MachineConfigError('user', 'must be `name[:group]`');
  }
  if (terminal) checkSize(terminal);
}

const lost = () => new MachineError('run', unavailable);

/** The result of the reply that ends a process. */
function exitOf(reply: RunMachineProcessResponse | undefined): ProcessExit {
  const message = reply?.message;
  if (message?.case !== 'exit') throw lost();
  const { outcome } = message.value;
  return {
    code: outcome.case === 'code' ? outcome.value : undefined,
    signal: outcome.case === 'signal' ? outcome.value : undefined,
  };
}

/** A process the guest has started. */
class Process implements MachineProcess {
  readonly stdout = new Output();
  readonly stderr = new Output();
  readonly stdin: ProcessInput | undefined;
  readonly exited: Promise<ProcessExit>;
  readonly #terminal: boolean;
  #ended = false;

  constructor(
    private readonly call: Call,
    replies: AsyncIterator<RunMachineProcessResponse>,
    options: ProcessOptions,
    private readonly killed: AbortController,
  ) {
    this.#terminal = options.terminal !== undefined;
    this.stdin = options.stdin
      ? { write: (data) => this.#write(data), end: () => this.#send({ case: 'eof', value: true }) }
      : undefined;
    this.exited = mapped('run', () => this.#pump(replies)).finally(() => {
      this.#ended = true;
      this.stdout.finish();
      this.stderr.finish();
      call.cancel();
    });
    // A process nobody awaits must not end the program when its stream fails.
    this.exited.catch(() => undefined);
  }

  async #pump(replies: AsyncIterator<RunMachineProcessResponse>): Promise<ProcessExit> {
    for (;;) {
      const next = await replies.next();
      const reply = next.done ? undefined : next.value;
      const message = reply?.message;
      if (message?.case === 'stdout') await this.stdout.push(message.value);
      else if (message?.case === 'stderr') await this.stderr.push(message.value);
      else return exitOf(reply);
    }
  }

  async #send(message: Message): Promise<void> {
    if (this.#ended) throw new MachineError('run', failedPrecondition);
    await this.call.write({ message });
  }

  async #write(data: Uint8Array | string): Promise<void> {
    const bytes = typeof data === 'string' ? Buffer.from(data) : data;
    for (let at = 0; at < bytes.length; at += maxStdin) {
      await this.#send({ case: 'stdin', value: bytes.subarray(at, at + maxStdin) });
    }
  }

  async resize(size: TerminalSize): Promise<void> {
    checkSize(size);
    if (!this.#terminal) throw new MachineConfigError('terminal', 'the process has none');
    await this.#send({ case: 'resize', value: size });
  }

  kill(): void {
    this.killed.abort(new Error('process killed'));
  }

  async [Symbol.asyncDispose](): Promise<void> {
    this.kill();
    await this.exited.catch(() => undefined);
  }
}

/**
 * Starts a process in a running machine and resolves once the guest has started it. A host or
 * guest that cannot run processes fails with kind `unsupported-capability`.
 */
export async function spawnProcess(
  target: ProcessTarget,
  argv: readonly string[],
  options: ProcessOptions = {},
): Promise<MachineProcess> {
  checkOptions(argv, options);
  if (!(await target.negotiate()).machineProcess) {
    throw new MachineError('run', failedPrecondition, { kind: 'unsupported-capability' });
  }
  const killed = new AbortController();
  const signal = AbortSignal.any(
    [target.transport.signal, killed.signal, options.signal].filter((s) => s !== undefined),
  );
  const call: Call = (await target.transport.machines()).duplex(
    MachinesService.method.runMachineProcess,
    signal,
  );
  const replies = call.responses[Symbol.asyncIterator]();
  await call.write({
    message: {
      case: 'start',
      value: {
        machineId: target.id,
        argv: [...argv],
        env: Object.entries(options.env ?? {}).map(([key, value]) => ({ key, value })),
        cwd: options.cwd ?? '',
        user: options.user ?? '',
        stdin: options.stdin ?? false,
        ...(options.terminal ? { terminal: options.terminal } : {}),
      },
    },
  });
  const first = await mapped('run', () => replies.next());
  if (first.done || first.value.message.case !== 'started') {
    call.cancel();
    throw lost();
  }
  return new Process(call, replies, options, killed);
}
