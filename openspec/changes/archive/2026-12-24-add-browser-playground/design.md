# Design

## Context

The existing landing has editable Three.js hardware. The separate browser demo is experimental and large.

## Goals / Non-Goals

Keep the original landing independent. Do not ship the prototype, simulate a prompt, or imply production virtualization.

## Decisions

Reuse the enclosure and one computer. Animate a reversible GSAP progress value and project the physical control into HTML. Keep a static alternative. Mount a separate terminal frame only on demand; remove it on power off. Configure the demo origin independently of production builds.

## Risks / Trade-offs

The demo requires compatible browser features and isolation headers. Show an actionable unavailable state instead of hiding startup failures. Closing discards the frame, not a guarantee of data erasure.
