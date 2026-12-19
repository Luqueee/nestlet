# Sources

What this standard takes from each source. Re-check the flagged word list against Wikipedia's page now and then; word fashions change.

## Style guides

- Google developer documentation style guide: second person, active voice, present tense, sentence-case headings, imperative task headings, timeless wording ("currently", "new"), descriptive link text, few notices, placeholders. https://developers.google.com/style/highlights
- Microsoft Writing Style Guide: one action per step, scannable content, copyable and runnable code examples. https://learn.microsoft.com/en-us/style-guide/welcome/
- Kubernetes documentation style guide and content types: concept, task, tutorial and reference templates; no "please", "just", "simply", "easy"; no "we"; present tense; meaningful example names. https://kubernetes.io/docs/contribute/style/style-guide/ and https://kubernetes.io/docs/contribute/style/page-content-types/
- GitLab documentation topic types: concept, task, reference, troubleshooting; task titles start with a verb; no "Overview" titles. https://docs.gitlab.com/development/documentation/topic_types/
- GOV.UK A to Z: plain replacements for leverage, robust, streamline; bold used sparingly. https://www.gov.uk/guidance/style-guide/a-to-z-of-gov-uk-style
- Write the Docs principles: skimmable, exemplary, current, nearby. https://www.writethedocs.org/guide/writing/docs-principles/
- Diátaxis: the four documentation types and keeping them apart. https://diataxis.fr/

## Machine-written text

- Wikipedia, "Signs of AI writing": vocabulary list, pattern catalogue (participle tails, copula avoidance, negative parallelism, rule of three, summaries, hedging), and the warning that surface fixes don't fix the underlying vagueness. https://en.wikipedia.org/wiki/Wikipedia:Signs_of_AI_writing
- Kobak et al., excess vocabulary in 15 million PubMed abstracts after LLMs arrived. https://arxiv.org/abs/2406.07016
- Developer complaints about generated docs being verbose and formulaic. https://news.ycombinator.com/item?id=47443129
- Simon Willison on unreviewed generated text. https://simonwillison.net/2024/May/8/slop/

## Docs sites studied

Next.js (three sections, how to use the docs), react.dev (Learn and Reference), Stripe (one page per API operation with parameters, returns and examples), Cargo book (getting started to reference ladder), Docker, Fly.io and E2B (one fast path to a first success on the landing page).

## Existing agent skills

- Prisma `docs-writer`: page shapes, the step rhythm (context, command, result, failure), and its list of model habits. https://github.com/prisma/web/blob/main/.claude/skills/docs-writer/SKILL.md
- Anthropic `doc-coauthoring`: testing a draft with a fresh subagent that has no context. https://github.com/anthropics/skills/blob/main/skills/doc-coauthoring/SKILL.md
- OneWave `technical-writer`: gather facts from source first, `[VERIFY]` markers, walk the steps in a clean state. https://github.com/OneWave-AI/claude-skills/blob/main/technical-writer/SKILL.md
- Mintlify writing reference: never invent a plausible detail, match the page you are in, smallest change for small requests. https://raw.githubusercontent.com/mintlify/docs/main/agent-context/context/skills/mintlify/reference/writing.md

## Where this standard differs

- Several guides say to drop the `$` prompt and put output in a separate block. The Nestlet site shows prompts and output in one block because its copy button copies only the commands. Follow code-samples.md.
- Kubernetes allows notes freely; Google says to use few. Nestlet allows at most three margin notes per page, each named after the situation it covers.
