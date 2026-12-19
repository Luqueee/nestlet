import type { ReactNode } from "react";
import { Link } from "react-router";

export function PageHeader({
  title,
  children,
  side,
}: {
  title: string;
  children: ReactNode;
  side?: ReactNode;
}) {
  return (
    <section className="flex items-center justify-between gap-10 border-b border-silver pt-7 pb-8">
      <div>
        <h1 className="doc-title">{title}</h1>
        <p className="mt-4 max-w-[65ch] text-lg leading-[1.55] text-smoke">{children}</p>
      </div>
      {side}
    </section>
  );
}

/**
 * Article with requirements and notes. The notes sit in a margin column only on wide screens;
 * below that they lead the page, so the article keeps room for long commands.
 */
export function Lesson({ children, aside }: { children: ReactNode; aside: ReactNode }) {
  return (
    <div className="mt-9 mb-12 grid gap-9 2xl:grid-cols-[minmax(0,1fr)_270px] 2xl:gap-16">
      <aside className="doc-aside grid gap-x-10 gap-y-6 rounded-lg border border-stone-light p-6 sm:grid-cols-2 2xl:order-last 2xl:block 2xl:self-start 2xl:rounded-none 2xl:border-0 2xl:border-l 2xl:p-0 2xl:pt-1 2xl:pl-7">
        {aside}
      </aside>
      <article className="doc-prose min-w-0">{children}</article>
    </div>
  );
}

export function Note({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="2xl:mt-8 2xl:first:mt-0">
      <div className="doc-tag">{title}</div>
      <div className="mt-2.5 text-[15px] leading-[1.55] text-smoke">{children}</div>
    </div>
  );
}

export function Checklist({ title, items }: { title: string; items: ReactNode[] }) {
  return (
    <div className="2xl:mt-8 2xl:first:mt-0">
      <div className="doc-tag">{title}</div>
      <ul className="mt-4 list-disc pl-4 marker:text-teal">
        {items.map((item, index) => (
          <li key={index} className="mb-3 pl-1 text-[15px] text-smoke">
            {item}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function Chapter({
  to,
  number,
  title,
  children,
}: {
  to: string;
  number: string;
  title: string;
  children: ReactNode;
}) {
  return (
    <Link
      to={to}
      viewTransition
      className="group flex items-center gap-5 border-t border-silver py-[19px] text-sm leading-normal"
    >
      <small className="font-mono text-xs text-smoke">{number}</small>
      <span>
        <b className="block text-lg font-[550] tracking-[-0.03em] group-hover:underline group-hover:underline-offset-4">
          {title}
        </b>
        <span className="mt-1 block text-smoke">{children}</span>
      </span>
      <Arrow className="ml-auto shrink-0 motion-safe:transition-transform motion-safe:group-hover:translate-x-0.5" />
    </Link>
  );
}

export function Arrow({ className }: { className?: string }) {
  return (
    <svg
      className={className}
      width="18"
      height="18"
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      aria-hidden="true"
    >
      <path d="M2 10H17M11 4l6 6-6 6" />
    </svg>
  );
}
