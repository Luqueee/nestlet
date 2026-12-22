# Proposal

## Why

`nestlet --version` fails, and argument errors show an obsolete command list containing `setup`.

## What Changes

- Print the installed CLI package version with `nestlet --version`, without contacting a host.
- Replace the stale argument-error usage with a short pointer to the current help, and expose the version option in help and completion.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `workspace-cli`: expose CLI version and current help for invalid arguments.

## Impact

The CLI parser, local output, help, shell completion and their focused tests change. No daemon, protocol or machine behavior changes.
