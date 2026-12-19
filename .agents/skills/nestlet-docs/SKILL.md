---
name: nestlet-docs
description: Write, edit or review Nestlet documentation so it reads like a careful engineer wrote it, not a model. Covers the docs site pages in web/app/routes/docs, the Markdown under docs/, READMEs and SDK reference text. Use when adding or changing a docs page, rewriting docs after a CLI or SDK change, reviewing a docs diff, or when someone says the docs sound generic, robotic or AI-written.
license: MIT
metadata:
  version: "1.0"
---

# Nestlet docs

Nestlet docs exist so a developer can run something real and know it worked. Every page is judged on two things: the reader succeeds, and the text sounds like a person who knows the system wrote it.

Developers stop trusting docs that read like a model wrote them. The giveaways are well known: stock words (robust, seamless, leverage), stock moves (", ensuring…", "not just X but Y", "In summary") and sentences that would fit any product. Treat style as a correctness problem. A vague sentence is a missing fact.

Read [references/style.md](references/style.md) before writing anything. It is the core of this skill.

## Workflow

1. **Pick the reader and the page type.** Write one sentence: "A <reader> who wants to <job>." Choose one type from the table below. If the page needs two types, it is two pages, or one page with a separate reference section at the end.
2. **Collect facts before prose.** Read the code, the CLI `--help`, the SDK types and the existing pages. Run every command you plan to show, in a clean environment, and keep the real output. A fact you cannot trace to code or a run gets `[VERIFY: what to check]` in the draft, never a plausible guess. Remove every `[VERIFY]` before publishing.
3. **Fill the template** for the page type from [references/templates.md](references/templates.md). Keep the order of sections.
4. **Write code samples** by [references/code-samples.md](references/code-samples.md).
5. **Style pass.** Run `scripts/check-style.sh <files>` from this skill's directory, then do the manual passes in style.md section 6. The script flags candidates; you decide. Fix the sentence, not the word: if a flagged sentence has no fact left after you delete the stock word, delete the sentence.
6. **Fresh-reader test.** Give the page, and nothing else, to a subagent. Ask it what it would type first, what it expects to see, and where it would get stuck. Fix every place it guesses wrong.
7. **Check the page** against the checklist at the end of this file and, for site pages, run the site checks (`npm run format:check`, `npm run lint`, `npm run typecheck`, `npm run build` in `web/`).

For a small fix (one wrong flag, one stale output), make the smallest edit and run steps 5 and 7 on that section only. Match the page you are in.

## Page types

| Type | Reader's question | Title form | Nestlet pages |
|---|---|---|---|
| Tutorial | "Show me it working." | Outcome, noun phrase or verb phrase: "Your first machine" | Your first machine |
| How-to | "How do I get X done?" | Imperative verb + object: "Run a web server" | Installation, Run a web server |
| Concept | "How does this work, and why?" | Noun phrase, never "Overview": "How Nestlet works" | How Nestlet works |
| Reference | "What exactly does this accept and return?" | The symbol: "machine.exec()" | machine.exec() |
| Troubleshooting | "What does this error mean?" | The exact error text | A section at the end of the page that causes it; its own page past about five entries |

The Introduction (`/docs`) is a landing page: what Nestlet is in two sentences, one copyable path to a first success, then links by intent. It is not a concept page.

Rules that keep types apart (Diátaxis, Kubernetes):
- Tutorials and how-tos link to concepts instead of explaining them inline. One sentence of why is fine.
- Reference describes and stops. No narrative, no advice beyond one line per field. Link to the how-to.
- Concept pages have no numbered steps. They may end with one "try it" example.

## Site conventions

- A page is a route in `web/app/routes/docs/<slug>.tsx`, registered in `web/app/routes.ts` and listed in `web/app/features/docs/nav.ts`. The order in `nav.ts` is the reading order and drives Previous/Next.
- `nav.ts` holds the title, group and meta description. The description is one sentence that names the outcome; it must not repeat the page's first sentence word for word.
- Use the shared parts in `web/app/features/docs/parts.tsx`: `PageHeader` (title plus one-paragraph lead), `Lesson` (article plus requirements and notes), `Checklist` for prerequisites, `Note` for side remarks, `Chapter` for links on landing pages.
- Prerequisites go in a `Checklist` titled "Before you start", "What you need" or "Requirements". Side notes get a two- or three-word title that names the situation ("No systemd?", "Network access"), not "Note" or "Tip".
- Use at most three notes per page. If a note is something the reader must do, it is a step, not a note.
- Code uses `CodeBlock` from `web/app/features/docs/code.tsx`. Its conventions are in code-samples.md.
- Internal links use `<Link to="/docs/…" viewTransition>`. Link text names the destination ("Review installation"), never "here" or "this page".

## Terminology

Use one name per thing. Do not vary words for style.

| Use | For | Don't use |
|---|---|---|
| Nestlet | The product | NestLet, nestlet (in prose) |
| `nestlet` | The CLI binary | the Nestlet CLI tool |
| `nestlet-host` | The host binary | daemon, server |
| host | The process that runs machines on your computer | daemon, backend, hypervisor |
| shared host | The host systemd starts for the CLI | system host, global host |
| private host | The host `Machine.start` starts for one program | embedded host |
| machine | One disposable microVM you start | VM, instance, sandbox, container, box |
| guest | The Linux system inside a machine, seen from inside | VM, sandbox |
| image | The OCI image a machine starts from | container image (except when contrasting with Docker) |
| catalog | The host's local store of images | cache, registry |
| overlay | The private writable layer of a machine | scratch disk, temp layer |
| forward, forwarded port | A guest TCP port published on `127.0.0.1` | expose, tunnel |
| microVM | Only in the product one-liner | in instructions |

Code, commands, flags, paths, environment variables, field and type names go in code font. Product UI labels (buttons in a terminal UI, menu items) go in bold. Nothing else is bold in prose.

## Checklist before publishing

1. The page has one type, one reader and one job, written down.
2. The title follows the type's form; headings are sentence case; task headings are imperative.
3. The lead says what the reader will have done or learned, in one or two sentences.
4. Prerequisites are exact (versions, files, settings) and sit before the first step.
5. Every command was run; every output block was pasted from that run and trimmed, not written by hand.
6. Every step has a context sentence, the code, and what the reader sees when it worked.
7. The page ends when the job is done: a verify step, cleanup, or the next link. No summary.
8. Failures the reader is likely to hit are next to the step that causes them.
9. `scripts/check-style.sh` ran; every hit was fixed or is a deliberate technical use.
10. The manual passes in style.md section 6 are done: specificity, rhythm, format.
11. Terms match the terminology table.
12. No `[VERIFY]`, TODO or placeholder text remains.
13. Links resolve and say where they go.
14. The fresh-reader subagent got through the page without guessing.
15. Site checks pass, and the page reads correctly at 390 px and at desktop width.

## Sources

This skill combines published style guides and existing docs skills. The full list, with what was taken from each, is in [references/sources.md](references/sources.md).
