## Why

`nestlet exec -i` and `nestlet run -i` can report exit code 1 for a command that ended well but did not read all its input. Measured on Linux x86-64 with 20 MB of input and 60 runs of each command:

- `sh -c 'exit 3'`: 30 runs failed with `attachment input closed`. The CLI took the end of the input stream for an error before it read the exit code.
- `sh -c 'exec <&-; sleep .1; echo end; exit 3'`: all runs failed, most of them with `the process's output was lost`. The guest agent took the closed pipe for a failure and terminated the command.

## What Changes

- The guest agent discards the input that a process no longer takes, and lets the process run to its end.
- The CLI stops sending input when the host closes it, and waits for the exit code, as `nestlet cp` already does.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `guest-processes`: a process that closes its standard input, or ends before it reads all of it, keeps its output and exit status.

## Impact

- `crates/nestlet-agent/src/platform/linux/process.rs`, so new guest initramfs images, and `crates/nestlet-runtime/src/cli/foreground.rs`.
- The SDKs get the first change with the engine. They read replies apart from sending input, so the CLI error does not apply to them.
- A machine that boots from its own system disk keeps the agent on that disk until the agent is updated.
