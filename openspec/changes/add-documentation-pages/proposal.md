# Proposal

## Why

The landing links to raw Markdown on GitHub. Visitors who want to try Nestlet need a short, ordered path from installation to a first machine, plus one worked example of the SDK. The pages are designed in Doop ("06 — Nestlet Docs · Developer manual"); this change brings them to the site.

## What Changes

- Add six documentation pages under `/docs` in `web/`: Introduction, Installation, Your first machine, How Nestlet works, Run a web server and `machine.exec()`.
- Share one layout: grouped side navigation with the current page in bold, breadcrumb, previous/next links and an experimental status.
- Show code in light blocks that name the language and the file or terminal, with a copy button. Shell blocks copy only the commands, not prompts or output.
- Point the header's Documentation link and the home and playground quickstart links to the new pages.
- Animate page changes inside the docs and between the home page and the docs with the View Transitions API.
- Serve prerendered `<path>/index.html` pages from `npm run preview` without a trailing slash.

Out of scope: search, versioned docs, generated API reference and pages beyond these six.

## Capabilities

### New Capabilities

- `documentation-pages`: a static developer manual served by the landing.

### Modified Capabilities

None.

## Impact

Only `web/`. Adds the `@fontsource/ibm-plex-mono` dependency. Pages are prerendered with the rest of the site; no runtime, SDK, CI or deployment changes.
