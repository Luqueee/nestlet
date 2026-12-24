# Proposal

## Why

The Nestlet hero lives in Doop. Designers need to experiment with its cube in a real browser without overwriting the reference or running a VM.

## What Changes

- Add a standalone React Router v8 app in `web/` with Tailwind CSS and a Three.js hero based on Estudio 01 C.
- Keep the headline, links and a static illustration usable without WebGL. Follow unpressed mouse movement subtly without capturing gestures.
- Explain why to use Nestlet between the hero and agent workspace, with a close-up of the stack, an environment comparison and scoped local measurements.
- Show one mini PC opening into three service layers below the hero. This illustrates a proposed agent workspace, not a working Docker integration.
- Preview local networking labs in the original enclosure with a physical switch and three connected machines.

## Capabilities

### New Capabilities

- `interactive-landing`: local preview and interaction with the Nestlet home page.

### Modified Capabilities

None.

## Impact

Only the new app needs frontend dependencies, its own npm lockfile and build commands. No changes to Doop, runtime, SDKs, Cargo workspace, CI or deployment.
