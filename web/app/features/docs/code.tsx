import { useEffect, useState, type MouseEvent, type ReactNode } from "react";

type Lang = "Shell" | "PowerShell" | "TypeScript" | "JSON";

/**
 * Shell code: lines starting with `$ ` (host) or `/ # ` (guest) are commands;
 * any other line is output and is left out of the copied text.
 */
export function CodeBlock({ lang, label, code }: { lang: Lang; label: string; code: string }) {
  const shell = lang === "Shell";
  const text = shell ? commands(code) : code;
  return (
    <figure className="relative my-4 rounded-lg bg-fog">
      <figcaption className="flex items-center gap-2 pt-[13px] pr-24 pl-4 text-xs text-smoke sm:pl-[18px]">
        <span className="font-[550] text-pine">{lang}</span>
        <span className="text-pewter" aria-hidden="true">
          /
        </span>
        <span>{label}</span>
      </figcaption>
      {text && <CopyButton text={text} />}
      <pre className="overflow-x-auto px-4 pt-2.5 pb-4 font-mono text-[13px] leading-[1.62] tracking-[-0.02em] [scrollbar-width:thin] sm:px-[18px] sm:text-sm">
        {/* The highlighter reads `//` as a comment, which would grey out a PowerShell URL. */}
        <code>{shell ? shellLines(code) : lang === "PowerShell" ? code : highlight(code)}</code>
      </pre>
    </figure>
  );
}

const prompt = /^(\$|\/ #) /;

export function commands(code: string) {
  return code
    .split("\n")
    .filter((line) => prompt.test(line))
    .map((line) => line.replace(prompt, ""))
    .join("\n");
}

function shellLines(code: string) {
  return code.split("\n").map((line, index) => {
    const match = prompt.exec(line);
    return (
      <span key={index} className={match ? undefined : "text-smoke"}>
        {index > 0 && "\n"}
        {match && <span className="text-teal">{match[1]} </span>}
        {match ? line.slice(match[0].length) : line}
      </span>
    );
  });
}

// One alternative per token kind; anything unmatched stays plain, so the output always equals the input.
const token =
  /(\/\/.*)|("[^"\n]*"(?=\s*:))|('[^'\n]*'|"[^"\n]*"|`[^`]*`)|\b(import|from|await|using|const|let|try|finally|if|return|new)\b|\b(\d[\d_]*|true|false|null)\b|(?<=\.)(\w+)(?=\()/g;
const tokenClass = [
  "text-smoke",
  "text-call",
  "text-teal",
  "font-medium text-keyword",
  "text-teal",
  "text-call",
];

function highlight(code: string) {
  const parts: ReactNode[] = [];
  let last = 0;
  for (const match of code.matchAll(token)) {
    parts.push(code.slice(last, match.index));
    const kind = match.slice(1).findIndex((group) => group !== undefined);
    parts.push(
      <span key={match.index} className={tokenClass[kind]}>
        {match[0]}
      </span>,
    );
    last = match.index + match[0].length;
  }
  parts.push(code.slice(last));
  return parts;
}

function CopyButton({ text }: { text: string }) {
  const [state, setState] = useState<"Copy" | "Copied" | "Failed">("Copy");

  useEffect(() => {
    if (state === "Copy") return;
    const timer = setTimeout(() => setState("Copy"), 1800);
    return () => clearTimeout(timer);
  }, [state]);

  async function copy(event: MouseEvent<HTMLButtonElement>) {
    const button = event.currentTarget;
    try {
      await navigator.clipboard.writeText(text);
      setState("Copied");
    } catch {
      // The Clipboard API is missing on plain-HTTP origins such as a LAN preview.
      setState(copyWithSelection(text) ? "Copied" : "Failed");
      button.focus();
    }
  }

  return (
    <button
      type="button"
      onClick={copy}
      className="absolute top-1.5 right-[9px] flex min-h-8 cursor-pointer items-center gap-[5px] rounded-md px-[9px] text-xs font-[450] text-smoke hover:bg-stone-light hover:text-basalt"
    >
      <svg
        width="14"
        height="14"
        viewBox="0 0 20 20"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.5"
        aria-hidden="true"
      >
        <rect x="7" y="7" width="10" height="10" rx="2" />
        <path d="M4 13H3a1 1 0 0 1-1-1V4a2 2 0 0 1 2-2h8a1 1 0 0 1 1 1v1" />
      </svg>
      <span aria-live="polite">{state}</span>
    </button>
  );
}

function copyWithSelection(text: string) {
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.append(area);
  area.select();
  try {
    return document.execCommand("copy");
  } catch {
    return false;
  } finally {
    area.remove();
  }
}
