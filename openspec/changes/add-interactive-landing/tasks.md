# Tasks

## 1. Independent website

- [x] 1.1 Create `web/` with React Router v8, TypeScript, Vite, Tailwind, Three.js, scoped ignores, lockfile and dev/build/preview/typecheck scripts. Add Oxlint and Oxfmt scripts for linting, formatting and checking formatting.
- [x] 1.2 Implement the responsive home route, chosen copy and working links. Document local startup inside `web/`.

## 2. Cube

- [x] 2.1 Model the enclosure and three stacked mini PCs with editable dimensions and materials and a local still fallback.
- [x] 2.2 Implement responsive sizing, reduced motion, graphics failure handling and resource cleanup.

- [x] 2.3 Improve canvas sharpness and add restrained entrance and mouse transitions. Verify pointer return, idle rendering and reduced motion.

- [x] 2.4 Replace drag rotation with mouse tracking only and fade in the first frame without visible loading text. Check drag, touch, loading and fallback states.

- [x] 2.5 Increase mouse tracking to ±3° horizontally and ±1.6° vertically.

- [x] 2.6 Animate one mini PC opening into the three service layers of the agent concept. Verify both scroll directions and static alternatives on mobile and desktop.

- [x] 2.7 Reveal the board and separate three modules without crossing the lid or guides. Test the reverse sequence.

- [x] 2.8 Smooth the machine's response to scroll steps and verify reversal, idle rendering and reduced motion.

- [x] 2.9 Build Local Labs with the full-width switch, one cable per node and a selector for the three proposed experiments. Check geometry, interaction, visibility and fallback rendering.

- [x] 2.10 Add Why Nestlet and verify the comparison and scoped measurements at 390 and 1440 px.

## 3. Verification

- [x] 3.1 Check clean install, live geometry edits, Oxlint, Oxfmt, typecheck, production build and preview without Doop or Nestlet services.
- [x] 3.2 Inspect the rendered scene and links at 390 and 1440 px, exercise mouse, touch and keyboard input, and check reduced motion and unavailable WebGL separately.
- [x] 3.3 Run strict OpenSpec validation and applicable repository checks, recording any missing prerequisites.

OpenSpec passed (25/25). With cargo-deny 0.22.3, protoc 36.2 and the pinned Go plugins installed outside the project, `scripts/test-verify.sh` passed and `scripts/verify.sh local` reached the architecture check. It failed because the existing `nestlet-rig` Cargo member is absent from `architecture-policy.json`. No policy or workspace changes were made.
