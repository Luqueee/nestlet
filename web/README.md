# Nestlet landing

Use Node.js 24 and npm inside `web/`. Run `npm ci`, then `npm run dev` and open the local URL printed by Vite. No Nestlet host or Doop connection is needed.

The shared shell lives in `app/root.tsx` and `app/components/`. Register pages in `app/routes.ts` and edit the homepage in `app/routes/home.tsx`.

The documentation lives under `/docs`. Each page is a route in `app/routes/docs/`; `layout.tsx` adds the side navigation, breadcrumb and previous/next links. Add a page to `app/routes.ts` and to the reading order in `app/features/docs/nav.ts`. Write code with `CodeBlock` from `app/features/docs/code.tsx`: in shell blocks, start commands with `$ ` (or `/ # ` inside a guest); other lines are output, and the copy button leaves them out. Write and review pages with the `nestlet-docs` skill in `.agents/skills/nestlet-docs/`.

The viewer lives in `app/features/cube/`: `model.ts` builds the enclosure, `mini-pc.ts` defines the stack, `surfaces.ts` holds materials and colors, `scene.ts` handles lighting and framing, and `cube.tsx` fades in the first rendered frame. Update `public/cube.webp` when changing the model: it is displayed with reduced motion or when WebGL is unavailable.

GSAP handles the entrance and subtle mouse tracking. The cube follows the mouse without dragging and returns to its initial view when the pointer leaves the page. Touch gestures scroll normally.

Scroll through “Inside the box” to lift the lid and reveal three containers inside the machine. Scroll back to close it. This illustrates a proposed agent workspace, not a live Docker session. `public/inside.webp` shows the expanded view without motion or WebGL.

In “Local labs”, stop a Kubernetes worker, send a batch through Kafka, or trigger Redis failover. Each tab rearranges the same enclosure. These are illustrated simulations, not running clusters. `public/labs.webp`, `public/labs-kafka.webp` and `public/labs-redis.webp` show the corresponding networks without motion or WebGL.

“Browser playground” loads a separate terminal only on power-on. For local testing, run the trusted prototype on `127.0.0.1:4180` alongside Vite, set `VITE_PLAYGROUND_URL=/_playground/terminal?embed` in `.env.local` and restart Vite. Dev and preview forward `/_playground/` to the prototype, so only the landing port (5173 or 4173) needs forwarding. A static deployment does not include that proxy or the prototype.

An absolute demo URL also works. The demo must allow the landing in `frame-ancestors`, support cross-origin isolation and send `playground:starting` within five seconds, then `playground:ready`, `playground:exit` or `playground:error`. Without a configured demo, the section offers local setup instead.

Run `npm run format` to apply Oxfmt. Check changes with `npm run format:check`, `npm run lint` (Oxlint), `npm run typecheck` and `npm run build`. Run `npm run preview` to serve `build/client` locally.
