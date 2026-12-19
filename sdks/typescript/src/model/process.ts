/** A terminal size. */
export interface TerminalSize {
  readonly rows: number;
  readonly cols: number;
}

export interface ProcessOptions {
  /**
   * Runs the image's `Entrypoint` followed by its `Cmd`, as `imageDefault` does for the primary
   * workload. Pass an empty `argv` to `spawn` with it: the host refuses both together, a system-disk
   * machine, and an image without a valid nonempty command.
   */
  readonly imageDefault?: boolean;
  /**
   * Environment variables added to the machine's base: the image config's `Env` for an image
   * machine, only a default `PATH` for a system-disk machine. A name given here replaces the base
   * value. Nothing is inherited from the agent or the caller.
   */
  readonly env?: Readonly<Record<string, string>>;
  /**
   * Absolute working directory in the machine's process root. Defaults to the image's working
   * directory for an image machine and `/` for a system-disk machine.
   */
  readonly cwd?: string;
  /**
   * `name[:group]`, each a name or a number, resolved by the guest in its own `/etc/passwd` and
   * `/etc/group`; an unknown name fails the start. Defaults to the image's user for an image
   * machine and root for a system-disk machine. It selects the identity only: it is not a
   * sandbox, and root and numeric ids are valid choices.
   */
  readonly user?: string;
  /** Whether the process takes input: `stdin` is set only then. Default `false`. */
  readonly stdin?: boolean;
  /** Runs the process on a pseudo-terminal; its stderr comes through `stdout`. */
  readonly terminal?: TerminalSize;
  /** Aborting kills the process, as `kill()` does. */
  readonly signal?: AbortSignal;
}

/** How a process ended: one of the two is set. */
export interface ProcessExit {
  readonly code: number | undefined;
  /** The number of the signal that ended it. */
  readonly signal: number | undefined;
}

export interface ProcessInput {
  /** Resolves once the guest can take more. */
  write(data: Uint8Array | string): Promise<void>;
  /** Ends the input; with a terminal this sends end-of-file (`^D`). */
  end(): Promise<void>;
}

/**
 * One process of a running machine. Its lifetime is its stream: `kill()`, an abort, closing the
 * client, and stopping, restarting or destroying the machine end it. Read `stdout` and `stderr`
 * together: a stream nobody reads holds the other back once about 1 MiB of it is queued.
 */
export interface MachineProcess extends AsyncDisposable {
  /** Set only when started with `stdin: true`. */
  readonly stdin: ProcessInput | undefined;
  readonly stdout: AsyncIterable<Uint8Array>;
  /** Empty with a terminal. */
  readonly stderr: AsyncIterable<Uint8Array>;
  /** Only with a terminal. */
  resize(size: TerminalSize): Promise<void>;
  /** Settles when the process ends; rejects when the stream fails or is killed. */
  readonly exited: Promise<ProcessExit>;
  /** Ends the process: the guest kills it when its stream goes away. */
  kill(): void;
}
