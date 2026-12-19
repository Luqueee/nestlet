# Design

## Context
The current switch and three PCs already share the hero materials.

## Goals / Non-Goals
Show topology, traffic and state without claiming to provision services or model real timings.

## Decisions
Use one Three.js stage with a shared enclosure, six reusable nodes and precomputed cable paths. Retract leads before moving hardware and reconnect afterwards. Keep roles in accessible HTML. Use GSAP for cancellable transitions, and one still per topology for reduced motion or unavailable graphics.

## Risks / Trade-offs
The wider Redis case needs adjusted framing. Check direct switches, interrupted transitions, keyboard operation and narrow screens.
