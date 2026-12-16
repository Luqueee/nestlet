# Design

## Context

`scripts/verify.sh` already provides local and integration verification. `nestlet-rig run` is the existing automated real-conformance coordinator and prepares its own runners and remote nodes.

## Goals / Non-Goals

**Goals:** Make the script the documented entry point for real conformance, without changing existing verification semantics or hiding the rig's result.

**Non-Goals:** Merge unrelated CI scripts, change scheduling, alter approval gates, or make real VMs part of default verification.

## Decisions

Add a dedicated mode that delegates to the existing rig command and forwards its arguments. Avoid requiring unrelated local-verification prerequisites for this mode. Document building or locating the rig consistently with the existing project conventions. Extend `scripts/test-verify.sh` with isolated fixtures for argument and exit-status forwarding, and retain existing fixtures.

## Risks / Trade-offs

Real conformance uses configured machines and network resources; keeping it opt-in avoids surprising destructive or expensive execution. Documentation must distinguish this entry point from direct rig diagnostic commands.
