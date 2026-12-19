# Design

## Context

The existing Node package is a TypeScript SDK, not a website. The visual reference is Doop → 02 — El cubo → 01 C, with the pale stacked units, not the earlier floating or branded variants.

## Goals / Non-Goals

Build the home route and editable 3D scene. Do not copy the prototype into the repository, integrate a VM, edit Doop, deploy, or add unrelated routes.

## Decisions

- Use local Oxlint and Oxfmt dev dependencies. Provide `lint`, `format` and read-only `format:check` scripts scoped to authored frontend files, excluding generated artifacts and other packages.

- Use React Router v8 with TypeScript and Vite in SPA mode, Tailwind through its Vite plugin, and an isolated npm package and lockfile. Keep the hero text and navigation in HTML, linking to the project repository, runtime guide and README setup section.
- Build the cube in Three.js using shared geometry and materials. Define dimensions, camera and colors together so design changes are local. Compute each device center from floor height and device thickness. Use warm white `#f5f5f1`, stone `#e1e2db`, silver `#c6cbc8`, sage `#8f9e89` and charcoal `#292d2b`. Keep branding off the devices.
- Render in the browser, reserving the canvas area without visible loading text. Use a local still for reduced motion or unavailable graphics. Dispose resources on unmount.
- Use GSAP to fade in the first rendered frame and offset the camera relative to the initial angle only during unpressed mouse movement. Stop drawing once settled and skip motion when reduced motion is requested. Supersample the canvas with a 1536-pixel cap per side.

- Keep the first screen intact. Reuse its chassis and surfaces in a separate scroll-driven Three.js view. Render only on progress or size changes. Use native scrolling and a sticky stage, not captured gestures. Show the expanded view without a scroll delay for reduced motion or unavailable WebGL.

- The computer is the boundary: its cover lifts vertically on four guides. Keep the three containers inside its footprint and below the cover throughout the scroll, including reverse motion.

- Reuse the enclosure and stack in Local Labs. Size the switch from the PC geometry, connect its ports with curved tubes and animate an illustrative packet over the selected route. Keep networking conceptual and avoid idle rendering outside the section.

## Risks / Trade-offs

A procedural model makes iteration easier than a baked asset but requires checking contact, framing and legibility at multiple widths. Test the fallback separately so it cannot hide a failed renderer during visual review.
