# Design

Treat `--version` as a local CLI command, like help: print `nestlet` and the runtime package version before resolving the host. Include it in the existing completion vocabulary and main help. Reject extra arguments.

Use a concise invalid-arguments message directing users to `nestlet --help` instead of maintaining a duplicate command list. Preserve the existing nonzero exit and stderr behavior.
