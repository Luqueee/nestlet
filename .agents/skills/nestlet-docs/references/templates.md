# Page templates

Keep the section order. Leave a section out only when the page has nothing true to put in it; never fill a section with generic text to make it complete.

## Tutorial

The reader learns by doing one complete thing that works. You are responsible for their success, so every step must work exactly as written on a fresh setup.

1. **Title.** The outcome: "Your first machine".
2. **Lead.** One or two sentences: what the reader will have done at the end. "Open a shell in a fresh Alpine machine, check which kernel it runs, then throw the machine away."
3. **What you need.** Exact prerequisites: installed tools and versions, files, settings, network access on first run.
4. **Steps.** One `<h2>` per step, imperative ("Open a shell in Alpine"). Each step: a context sentence that says why or what happens, the code, then what the reader sees when it worked. Put the most likely failure for that step right after it.
5. **Finish.** The last step proves the result or cleans up ("Confirm the machine is gone"). Then the pager. No recap.

Don't explain concepts beyond one sentence. Link to the concept page.

## How-to

The reader already knows what they want. Get them there with the fewest steps.

1. **Title.** Imperative verb plus object: "Run a web server". For setup pages, the task name: "Installation".
2. **Lead.** What the reader gets, and the main tool used. One or two sentences.
3. **Before you start.** Prerequisites as a checklist. Settings the reader must change come first as their own step if they are part of the task.
4. **Steps.** Same rhythm as a tutorial: context, code, expected result, likely failure. Optional steps start with "Optional:".
5. **Verify.** A command whose output proves the task worked, with that output.
6. **Clean up** if the task leaves something running or on disk.
7. **Troubleshooting** for failures that don't belong to one step: exact error text as the heading, cause, fix.

## Concept

The reader wants a correct mental model, usually to make a decision or to debug.

1. **Title.** A noun phrase or a question the page answers: "How Nestlet works". Never "Overview" or "Introduction".
2. **Lead.** What the page explains, in one sentence, in terms of something the reader does.
3. **Diagram** when the idea has parts or stages. Label it with the terms from the glossary.
4. **Sections** that each answer one question ("Who runs the command?"). Definitions in plain words, the reason things are built this way, and what follows for the reader.
5. **Try it** (optional): one short example that makes the idea visible, with its output.
6. **Margin notes** for scope and for where the model breaks ("A machine you stop through the SDK can keep its disk").

No numbered procedures. No marketing claims; a concept page sells nothing.

## Reference

The reader is looking something up mid-task. Be complete, exact and boring.

1. **Kicker and title.** The owner and kind ("Machine / Instance method"), then the symbol as code: `machine.exec()`.
2. **One-line description.** What it does, starting with a verb.
3. **Signature** exactly as in the source types.
4. **Parameters.** Every parameter: name, type, whether it is optional, default, one sentence of meaning. Take the text from the type definitions and doc comments, then fix their wording.
5. **Example.** One runnable call with its result.
6. **Return value.** Every field with type and meaning.
7. **Errors.** What resolves and what rejects or throws, with the error type.
8. **Common use** (optional): a second example for the most frequent real case, such as handling a nonzero exit.

No narrative and no advice beyond one sentence per field. Regenerate this page when the SDK types change.

## Troubleshooting entry

1. **Heading.** The exact message the reader sees, in code font, or the symptom in their words if there is no message ("The forwarded port resets the connection").
2. **Cause.** One or two sentences.
3. **Fix.** The command or setting.
4. **Check.** How the reader confirms it is fixed.

## Landing page (`/docs`)

1. What Nestlet is, in two sentences, with the one fact that sets it apart.
2. One button to the fastest path to a working machine.
3. Links grouped by intent ("Choose your starting point", "Put it to work", "Look up a method"), each with a one-line description that says what the reader will do there.
4. One short code example with its requirements.

## Site skeleton

```tsx
import { CodeBlock } from "../../features/docs/code";
import { docMeta } from "../../features/docs/nav";
import { Checklist, Lesson, Note, PageHeader } from "../../features/docs/parts";

export const meta = () => docMeta("/docs/<slug>");

export default function Page() {
  return (
    <>
      <PageHeader title="<Title>">
        <One or two sentences: what the reader will have done.>
      </PageHeader>
      <Lesson
        aside={
          <>
            <Checklist title="Before you start" items={["<exact prerequisite>"]} />
            <Note title="<Situation?>"><What to do about it.></Note>
          </>
        }
      >
        <h2><Imperative step></h2>
        <p><Context: why this step, or what it does.></p>
        <CodeBlock lang="Shell" label="Terminal" code={"$ <command>\n<real output>"} />
        <p><What the reader sees when it worked.></p>
      </Lesson>
    </>
  );
}
```

Then add the page to `pages` in `web/app/features/docs/nav.ts` (path, group, title, description) and to `web/app/routes.ts`.
