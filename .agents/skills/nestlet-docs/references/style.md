# Writing style

This is the part of the standard that matters most. Readers forgive a missing page sooner than a page that wastes their time with text that sounds generated.

## 1. What makes docs read as machine-written

A model writes the most probable sentence. The most probable sentence about a product is the one that fits every product: "a powerful, flexible way to streamline your workflow". It contains no fact the reader can check, so the reader stops reading closely and starts skimming for code. Wikipedia's editors describe the same effect: generated text replaces specific facts with "generic, positive descriptions".

The surface signs come from that one habit:

- **Stock vocabulary.** Words that became far more frequent after 2022 (delve, crucial, robust, showcase, underscore, landscape). A study of 15 million PubMed abstracts found these "style words" jumped abruptly once LLMs arrived.
- **Stock moves.** A fact followed by ", ensuring…", "not just X but Y", lists of exactly three adjectives, a closing "In summary" paragraph.
- **Stock structure.** Every point a bold-lead bullet, a heading every two paragraphs, sentences all the same length, warm openers and congratulations.

Removing the words is not the fix. If you delete "robust" and the sentence still says nothing specific, it is still a bad sentence. The fix is always the concrete thing: the command, the number, the default, what appears on screen.

## 2. Principles

1. **Say the concrete thing.** Each sentence states a behavior, a value, a command or a result the reader can check. If a sentence could appear in another product's docs unchanged, rewrite it with a Nestlet fact or delete it.
2. **Commit.** Write what the system does, in the present tense. If you are not sure, find out or mark `[VERIFY: …]`. Never hedge ("may", "in some cases", "typically") to cover a gap in your knowledge. Use "may" only for real variability, and then say what it depends on.
3. **Talk to one person.** Second person, active voice: "Run `nestlet setup`." Not "we", not "the user", not "one".
4. **Use plain verbs.** "Is", "has", "runs", "starts", "uses". Not "serves as", "boasts", "leverages", "utilizes".
5. **Don't sell.** The reader already chose Nestlet. No adjectives that praise the product: powerful, seamless, effortless, blazing, cutting-edge, intuitive.
6. **Don't narrate the document.** No "In this guide we'll…", "Let's take a look", "As mentioned above", "Now that you have…". Start with the action.
7. **Stop when you are done.** No summary of what the reader just did, no congratulations. End with the verify step, cleanup, or the next link.
8. **Explain why with a fact, once.** "Use an argument array. A string goes through the guest shell, so a path with a space becomes two arguments." That is better than "for safety and reliability".
9. **Name limits where the reader hits them.** "The forwarded port listens on `127.0.0.1` only." Saying what a tool doesn't do is part of describing it.
10. **Vary the rhythm.** Mix short sentences with longer ones. Don't start three paragraphs the same way. A two-word sentence is fine when the content is two words.

## 3. Flagged words

Flag density, not a single hit. One "key" in a sentence about an SSH key is correct. Five words from this list in one section means the section was not written from facts.

| Flagged | Write instead |
|---|---|
| leverage, utilize, make use of | use |
| robust, comprehensive, powerful, flexible | what it handles: "retries until…", "accepts a string or an array" |
| seamless(ly), effortless(ly), easily, simply, just | delete, or show the step |
| streamline, enhance, empower, unlock, elevate, supercharge | simplify, improve, let you; or name the action |
| crucial, essential, vital, pivotal, key (as adjective) | delete, or say what breaks without it |
| delve, deep dive, dive into, explore | read, cover, "how X works" |
| landscape, ecosystem, realm, world of, journey | the specific noun |
| highlight, underscore, showcase, emphasize (as verbs) | show, state, or delete |
| serves as, functions as, acts as, boasts, offers | is, has, runs |
| Additionally, Moreover, Furthermore, Notably, Importantly | "Also", or just start the sentence |
| a testament to, plays a role in, is designed to | say what it does |
| it's important to note, it's worth noting, keep in mind, note that | delete the opener and keep the fact |
| in order to | to |
| please, please note | delete |
| currently, latest, soon, at the moment, going forward | delete, or give the version |
| we, our, us | you, or the name of the thing that acts (the host, the CLI) |
| click here, here, this link, learn more | the destination's name |
| in summary, in conclusion, overall, to sum up | delete the paragraph |
| Let's…, Whether you're X or Y, In today's… | delete |

The script `scripts/check-style.sh` finds most of these. It cannot judge them.

## 4. Flagged patterns

| Pattern | Looks like | Fix |
|---|---|---|
| Participle tail | "…in its own machine, ensuring isolation." | Cut the tail. If the consequence matters, make it a sentence with a fact. |
| Copula avoidance | "The host serves as…", "The SDK offers…" | "The host is…", "The SDK has…" |
| Negative parallelism | "not just X but Y", "isn't X, it's Y" | State Y. Keep at most one per page, and only if the reader really expects X. |
| Rule of three | "fast, secure and lightweight" | Keep the one you can back with a fact. Three items are fine when there really are three. |
| Vague link | "associated with", "related to", "in connection with" | Name the relation: "boots from", "listens on", "writes to". |
| Vague authority | "best practice suggests", "it is recommended" | Give the instruction and the reason. |
| Hedge for missing facts | "details may vary", "in most cases" | Find the fact or mark `[VERIFY]`. |
| Narration | "In this section we'll…", "Now that you've…" | Start with the action. |
| Summary | "In summary, you…" | Delete. |
| Enthusiasm | "Congratulations!", "That's it!", "Awesome", emoji | Delete. Say what is now true. |
| Bold-lead bullets | "**Isolation:** … **Speed:** …" | A paragraph, or a table if the items are the same kind. |
| Heading inflation | A heading every one or two paragraphs | Merge sections until each heading covers a step or a real topic. |
| Dash drama | "The host — started on demand — listens…" | Two sentences, or a comma. Don't use em dashes in docs prose. |
| Vague result | "You should see it working." | The exact output, or what changes on screen. |

## 5. Rewrites

Each "after" uses a fact from the current docs or code. Copy the method, not the sentences.

1. **Copula.** Before: "The host serves as the bridge between the CLI and your machines." After: "The host starts and stops machines. The CLI sends it requests over a Unix socket."
2. **Participle tail.** Before: "Guests start offline, ensuring your workloads stay secure." After: "Guests start offline. To let one reach the network, set `"nat": true` in `host.json`."
3. **Negative parallelism.** Before: "A machine isn't just a container, it's a full virtual machine." After: "Each machine runs its own Linux kernel."
4. **Didactic opener.** Before: "It's important to note that the forwarded port is only reachable locally." After: "The forwarded port listens on `127.0.0.1` only."
5. **Narration.** Before: "In this guide, we'll walk through how to run a web server inside Nestlet." After: "Start an HTTP server in a machine and reach it from your computer."
6. **Hype.** Before: "Nestlet seamlessly leverages robust isolation to unlock powerful local experimentation." After: "Each command runs in its own machine. When the command exits, Nestlet deletes the machine and its overlay."
7. **Vague authority.** Before: "Best practice suggests binding to 0.0.0.0." After: "Bind the server to `0.0.0.0`. A server that listens only on the guest's loopback can't be reached through the forward."
8. **Hedge.** Before: "In some cases, `Machine.start` may start its own host." After: "`Machine.start` starts a private host unless `NESTLET_SOCKET` is set."
9. **Rule of three.** Before: "Nestlet is fast, secure and lightweight." After: one claim with its evidence, or nothing. "Each machine has its own kernel" is checkable; "lightweight" is not.
10. **Summary.** Before: "In summary, you installed Nestlet, ran setup and started your first machine." After: delete it and end with the next page link.
11. **Audience opener.** Before: "Whether you're testing a script or running a service, Nestlet has you covered." After: "Use `nestlet run` for one command. Use the SDK when a program needs to start machines."
12. **Bold-lead bullets.** Before: "**Isolation:** Each machine is separate. **Simplicity:** Setup is easy." After: "Each machine has its own kernel and its own overlay. `nestlet setup` prepares the host in one command."
13. **Connector.** Before: "Additionally, you can pass any image." After: "Any image works: `nestlet run -it debian /bin/bash`."
14. **Vague result.** Before: "You should see the server respond." After: "curl prints the directory listing, starting with `<!DOCTYPE HTML>`."
15. **Enthusiasm.** Before: "Congratulations! 🎉 You've successfully created your first machine!" After: "The machine is gone: `nestlet ps` no longer lists it."
16. **Dash.** Before: "The host — which systemd starts on demand — listens on a Unix socket." After: "systemd starts the host on demand. The host listens on a Unix socket."
17. **Filler adverb.** Before: "Simply run `nestlet setup` and you're good to go." After: "Run `nestlet setup`."
18. **Time words.** Before: "Nestlet currently supports Linux, with more platforms coming soon." After: "Installation covers Linux x86-64."

## 6. Manual passes

Run these after the script, in order. Each takes a minute on a normal page.

1. **Specificity.** For each paragraph ask: could this appear in another product's docs? If yes, replace it with a Nestlet fact or delete it.
2. **Deletion.** For each sentence ask: what fact does the reader lose if I delete it? If none, delete it. Expect to cut a fifth of a first draft.
3. **First sentences.** Read only the first sentence of every paragraph. Together they should tell the page's story. If one is a throat-clearing line ("There are several ways to…"), cut it and promote the next sentence.
4. **Rhythm.** Read the page aloud, or at least in your head at speaking speed. Where three sentences in a row have the same length and shape, change one. Where you run out of breath, split.
5. **Format.** Headings are sentence case. Bold only on UI labels. Lists hold items of the same kind; a list of one or two items is a sentence. No emoji, no em dashes, straight quotes in code.
6. **Claims.** Every number, default, flag, path and output traces to code or to a run you made. Unverified claims become `[VERIFY: …]` and block publishing.
7. **Depth check.** If a pass only swapped words, go back to pass 1. Surface fixes on a vague page produce a vague page that is harder to spot.

## 7. What good sounds like

Short extracts from docs that developers trust. Notice the specific claims, the opinions with reasons, and the absence of praise.

- SQLite: "SQLite is not directly comparable to client/server SQL database engines … since SQLite is trying to solve a different problem." It states what the tool is not, and why. (sqlite.org/whentouse.html)
- Go: "A straightforward translation of a C++ or Java program into Go is unlikely to produce a satisfactory result." A definite opinion the reader can act on. (go.dev/doc/effective_go)
- Kubernetes: "This command starts a proxy." Present tense, subject first, no adjectives. (kubernetes.io style guide)

Style rules are tools for this result, not a detector to evade. Older human writing also uses triads and the occasional dash. A page passes when a reader gets facts from every sentence, not when it scores clean.
