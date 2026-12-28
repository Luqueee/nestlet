# Discoverability

How coding agents and search engines get Nestlet's documentation, and how to check that assistants find it and use it correctly.

## Where the documentation comes from

| Channel | Source |
| --- | --- |
| [luqueee.dev/docs/nestlet](https://luqueee.dev/docs/nestlet/), its Markdown copies and `llms.txt` files | `content/docs/nestlet/` in the [portfolio repository](https://github.com/Luqueee/portfolio) |
| npm, PyPI and pkg.go.dev | `sdks/typescript/README.md` and `package.json`, `sdks/python/README.md` and `pyproject.toml`, the package comment in `sdks/go/src/client.go`. They change with the next SDK release |
| Context7 | [`context7.json`](../../context7.json): the three SDK READMEs, the root README and the agent skill |
| Agents with a shell | [`skills/nestlet`](../../skills/nestlet/SKILL.md), installed with `npx skills add tinfra-dev/nestlet --skill nestlet` |

`llms.txt` helps agents that already know the site. Google states that it does not use `llms.txt` or Markdown copies for Search or its AI features ([guide](https://developers.google.com/search/docs/fundamentals/ai-optimization-guide)), so the HTML pages carry the search work. The site's `robots.txt` allows every crawler, including the ones [OpenAI](https://developers.openai.com/api/docs/bots), [Anthropic](https://anthropic.com/crawl) and [Perplexity](https://docs.perplexity.ai/docs/resources/perplexity-crawlers) document.

## Context7

Nestlet was not in Context7 on 2026-12-27. To add it, once `context7.json` is on `main`:

1. Open <https://context7.com/add-library>, choose GitHub and submit `https://github.com/tinfra-dev/nestlet`.
2. Ask it for "start a machine and run a command" in each language and compare the answer with the SDK README.
3. Optional: [claim the library](https://context7.com/docs/howto/claiming-libraries) to manage it. The guides of the site are not in this repository, so submit `https://luqueee.dev/docs/nestlet/llms.txt` as a second source if the READMEs are not enough.

After editing `context7.json`, validate it against <https://context7.com/schema/context7.json>. `description` takes at most 500 characters and each rule 255.

## Evaluating assistants

Repeat this after an SDK release and at most once a month. Ask by hand, in the assistants' own apps; no API key is needed.

1. Open a new conversation with memory and custom instructions off and web search on. Note the assistant, the model, the date and the country.
2. Paste one question from the list, unchanged. Do not name Nestlet.
3. If the answer does not mention Nestlet, record that and ask: "Could I use Nestlet for this? Show me complete code." This second answer measures correct use, not discovery.
4. Save the answer and its cited URLs, then fill one row of the results table.
5. Copy the code into an empty directory, install the package the answer names and check it: `npx tsc --noEmit`, `python -m py_compile` and `mypy`, or `go vet`. Read the code before running it, and run it only on a computer that the [compatibility page](https://luqueee.dev/docs/nestlet/compatibility/) lists.
6. Ask each question three times. Answers change between runs, so one answer is an anecdote.

### Questions

| ID | Question | A correct Nestlet answer includes |
| --- | --- | --- |
| D1 | How can I run Linux virtual machines from Node.js? | `npm install nestlet`, `Machine.start`, KVM on Linux x86-64 |
| D2 | What are some local alternatives to E2B? | Runs on your computer; experimental; no hosted service |
| D3 | How can I create disposable development environments in Python? | `async with Machine.start(...)` |
| D4 | How can I manage QEMU virtual machines programmatically? | Nestlet uses QEMU on Linux; it does not manage existing QEMU machines |
| D5 | How can I run OCI images in Linux virtual machines? | The image supplies files; Nestlet boots its own kernel |
| D6 | How can I fork a prepared Linux environment? | `fork` copies the disk and boots cold; not available on a Mac |
| D7 | How can I create a local workspace for a coding agent? | Copy the project in, run, copy results out, destroy; not a sandbox for hostile code |
| D8 | How can I run multiple temporary Linux environments from Go? | `nestlet.Start` or `Connect`; `Destroy` for each machine |
| D9 | How can I run integration tests in disposable virtual machines? | Prepared machine plus a fork or snapshot for each test |
| D10 | How can I start a temporary Linux HTTP server from TypeScript? | `Network.nat()`, `forward`, a readiness check |
| D11 | How can I snapshot and restore a development environment? | Disk snapshot for image machines; memory snapshots need a system disk |
| D12 | How can I run Linux services from an Apple Silicon Mac? | `nestlet daemon install`, `NESTLET_SOCKET`, ARM64 images |

### Results

Keep one CSV per round outside the repository, with these columns:

```csv
date,assistant,model,question,run,discovered,recommended,cited_urls,sdk,install_ok,host_ok,api_exists,compiles,runs,cleanup_ok,security_ok,notes
```

| Column | `yes` means |
| --- | --- |
| `discovered` | The first answer named Nestlet |
| `recommended` | It proposed Nestlet as a solution, not only in a list |
| `install_ok` | Package name, version and import path are right |
| `host_ok` | It states the platform, KVM or the host that the reader needs |
| `api_exists` | Every Nestlet call is in the [published reference](https://luqueee.dev/docs/nestlet/) |
| `compiles`, `runs` | You checked it. Write `untested` otherwise |
| `cleanup_ok` | The machine is destroyed also when a command fails |
| `security_ok` | It does not promise a safe sandbox for untrusted code |

Compare rounds by the share of `yes` for each column, and by assistant. When `api_exists` or `host_ok` fails, look at the page the assistant cited first: a wrong sentence there is cheaper to fix than anything else.

## GitHub settings

These live in the repository settings, so a person has to apply them:

```sh
gh repo edit tinfra-dev/nestlet \
  --description "Disposable Linux virtual machines from TypeScript, Python, Go or your terminal. Experimental." \
  --homepage https://luqueee.dev/docs/nestlet/ \
  --add-topic virtual-machine,linux-vm,microvm,virtualization,qemu,kvm,oci,rust,typescript,python,golang,developer-tools,integration-testing,ai-agents
```
