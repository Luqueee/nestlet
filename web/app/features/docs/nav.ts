export const pages = [
  {
    path: "/docs",
    group: "Get started",
    title: "Introduction",
    description: "Run a command in a disposable Linux microVM on your own computer.",
  },
  {
    path: "/docs/installation",
    group: "Get started",
    title: "Installation",
    description:
      "Install the Nestlet CLI and host on Linux, an Apple Silicon Mac or Windows, then run nestlet daemon install.",
  },
  {
    path: "/docs/first-machine",
    group: "Get started",
    title: "Your first machine",
    description: "Open a shell in a fresh Alpine machine and throw it away.",
  },
  {
    path: "/docs/how-it-works",
    group: "Concepts",
    title: "How Nestlet works",
    description: "Follow one command into a guest and see what survives when it ends.",
  },
  {
    path: "/docs/web-server",
    group: "Guides",
    title: "Run a web server",
    description: "Start an HTTP service in a guest and reach it from your computer.",
  },
  {
    path: "/docs/reference/machine-exec",
    group: "TypeScript SDK",
    title: "machine.exec()",
    description: "Run a command as root inside a guest and collect its output and exit status.",
  },
] as const;

export type DocPath = (typeof pages)[number]["path"];

export const groups = [...new Set(pages.map((page) => page.group))];

export function docMeta(path: DocPath) {
  const page = pages.find((entry) => entry.path === path)!;
  return [
    { title: `${page.title} — Nestlet docs` },
    { name: "description", content: page.description },
  ];
}
