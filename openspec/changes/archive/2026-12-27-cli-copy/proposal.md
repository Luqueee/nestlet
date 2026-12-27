## Why

The CLI has no way to move files in or out of a machine. A user, or an AI agent, has to create a volume before starting the machine to get a project in, and has no simple way to get reports or build outputs back.

## What Changes

- Add `nestlet cp [--exclude NAME]... SOURCE DEST`, which copies a file or a directory between the local computer and a running machine.
- One side is `MACHINE:PATH`. No API, protocol or host change.
- A later change adds an agent skill that uses it.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `workspace-cli`: a new command to copy files with a machine.

## Impact

The `nestlet` CLI on Linux, macOS and Windows (parser, help, shell completion, new copy module) and its docs. The image of the machine needs `sh` and `tar`.
