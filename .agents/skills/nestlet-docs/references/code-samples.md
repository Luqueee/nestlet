# Code samples

Readers copy code first and read prose second. A sample that fails as written costs more trust than any sentence.

## Every sample

- **Run it before you publish it.** Paste output from that run. Trim long output with a line that is visibly not output (`…`), never by inventing a shorter version.
- **Complete for its purpose.** A reader who copies the block and runs it gets the result the text promises. Show imports in TypeScript files. If the sample depends on a previous step, say so in the sentence before it.
- **Introduce it.** One sentence before the block says what it does or where it goes ("Save this as `server.mts`."). Don't repeat the code in prose.
- **Realistic values.** Real image names (`alpine`, `python:3.13-alpine`), real ports, real paths. No `foo`, `bar`, `my-thing`. Use `example.com` for domains.
- **Placeholders** are `UPPER_SNAKE` (`PORT`, `IMAGE`) and the sentence before the block says what to replace each one with. Don't use placeholders where a real working value exists.
- **Minimal.** Leave out options the step doesn't need. Show an option only when the text explains it.
- **One version of the truth.** When the CLI or SDK changes, update the samples first, rerun them, then fix the prose around them.

## `CodeBlock` conventions on the site

```tsx
<CodeBlock lang="Shell" label="Terminal" code={"$ nestlet run alpine uname -s\nLinux"} />
```

- `lang` is the language shown in the header: `Shell`, `TypeScript` or `JSON`. Add a language to the `Lang` type in `code.tsx` before using a new one.
- `label` is where the code goes: a file path (`~/.config/nestlet/host.json`, `server.mts`) or the terminal that runs it (`Terminal`, `Terminal 1`, `Terminal 2`, `Alpine guest`). Number terminals only when the page uses more than one at a time.
- In `Shell` blocks, a line starting with `$ ` is a command on your computer and a line starting with `/ # ` is a command inside a guest. Every other line is output: it renders dimmed and the copy button leaves it out. So commands and their output can share one block, and copying still gives only runnable commands.
- A `Shell` block with no command line (an error message to recognize, for example) shows no copy button.
- One command per line. Don't join commands with `&&` to save lines unless the second must not run when the first fails, and then say so.
- Long commands stay on one line; the block scrolls. Don't break them with `\` only to fit the column.
- `TypeScript` and `JSON` blocks copy exactly what they show, so they must be valid as shown.

## Output

- Show the output the reader needs to decide whether the step worked, and stop there.
- If output varies (ports, IDs, timings), show one real run and say in the text which part varies ("replacing `PORT` with the port the script printed").
- If the expected result is that nothing is printed, say so in the text.
- If a step normally prints an error first (for example a connection reset while a server starts), show it and explain it. Hiding it makes readers think they failed.

## SDK samples

- Use the public package name (`nestlet`) in imports, never a relative path into the repo.
- Use `await using` for machines in examples so cleanup is visible and automatic.
- Check every symbol, option and field name against the SDK's exported types (`sdks/typescript/src`). Don't document an option the types don't have.
- When samples for several SDKs exist, they do the same thing with the same values.
