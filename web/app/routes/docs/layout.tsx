import { Link, Outlet, useLocation } from "react-router";
import { groups, pages } from "../../features/docs/nav";

export default function DocsLayout() {
  const { pathname } = useLocation();
  // Only the six docs routes render this layout, so the lookup always succeeds.
  const index = pages.findIndex((page) => page.path === pathname.replace(/(.)\/$/, "$1"));
  const page = pages[index];
  const previous = pages[index - 1];
  const next = pages[index + 1];

  return (
    <div data-docs className="border-t border-silver lg:grid lg:grid-cols-[232px_minmax(0,1fr)]">
      <aside className="hidden border-r border-stone-light bg-fog lg:block">
        {/* The rail's background fills the column; the list itself stays in view while the page scrolls. */}
        <div className="sticky top-0 max-h-svh overflow-y-auto px-7 pt-7 pb-10">
          <DocsNav current={page.path} />
        </div>
      </aside>
      {/* Small screens: the page list folds into a bar that stays at the top. Keyed by page so it closes after a link is followed. */}
      <details
        key={page.path}
        className="group sticky top-0 z-10 border-b border-stone-light bg-chalk/95 px-5 backdrop-blur open:shadow-[0_16px_24px_-16px_rgb(0_0_0/0.25)] sm:px-[4.5%] lg:hidden"
      >
        <summary className="flex min-h-12 cursor-pointer list-none items-center gap-2 text-sm [&::-webkit-details-marker]:hidden">
          <span className="text-smoke">{page.group} /</span>
          <b className="truncate font-medium">{page.title}</b>
          <span className="ml-auto flex items-center gap-1.5 text-smoke">
            Menu
            <span className="inline-block group-open:rotate-180" aria-hidden="true">
              ▾
            </span>
          </span>
        </summary>
        <div className="max-h-[70svh] overflow-y-auto pt-1 pb-5">
          <DocsNav current={page.path} touch />
        </div>
      </details>
      <main className="min-w-0 bg-chalk px-5 pt-6 pb-14 sm:px-[4.5%] lg:px-14 lg:pt-8">
        <div className="mx-auto max-w-[1060px] 2xl:max-w-[1200px]">
          <div className="[view-transition-name:doc-page]">
            <div className="hidden items-center gap-2 text-sm text-smoke lg:flex">
              <Link to="/docs" viewTransition className="hover:text-basalt">
                Docs
              </Link>
              <span aria-hidden="true">/</span>
              {page.group}
              <span aria-hidden="true">/</span>
              <b className="font-medium text-basalt">{page.title}</b>
              <span className="ml-auto hidden font-mono text-xs sm:inline">
                <span className="mr-2 inline-block size-[7px] rounded-full bg-teal" />
                Experimental
              </span>
            </div>
            <Outlet />
            <nav aria-label="Pages" className="mt-12 grid grid-cols-2 gap-5 sm:gap-12">
              {previous ? <Pager page={previous} label="Previous" /> : <div />}
              {next && <Pager page={next} label="Next" end />}
            </nav>
          </div>
        </div>
      </main>
    </div>
  );
}

function DocsNav({ current, touch }: { current: string; touch?: boolean }) {
  return groups.map((group) => (
    <section
      key={group}
      className="mt-3 border-t border-stone-light pt-3 first:mt-0 first:border-0 first:pt-0"
    >
      <h2 className="mb-1 text-sm font-semibold tracking-[-0.02em] text-basalt">{group}</h2>
      <ul>
        {pages
          .filter((page) => page.group === group)
          .map((page) => (
            <li key={page.path}>
              <Link
                to={page.path}
                viewTransition
                aria-current={page.path === current ? "page" : undefined}
                className={`block text-smoke hover:text-basalt aria-[current=page]:font-[650] aria-[current=page]:text-shadow ${touch ? "py-2 text-[15px]" : "py-1 text-sm"}`}
              >
                {page.title}
              </Link>
            </li>
          ))}
      </ul>
    </section>
  ));
}

function Pager({
  page,
  label,
  end,
}: {
  page: (typeof pages)[number];
  label: string;
  end?: boolean;
}) {
  return (
    <Link
      to={page.path}
      viewTransition
      className={`group border-t border-silver pt-4 ${end ? "text-right" : ""}`}
    >
      <small className="doc-tag block">{label}</small>
      <strong className="mt-2 block font-display text-[1.375rem] leading-tight font-normal sm:text-[1.875rem] tracking-[-0.03em] group-hover:underline group-hover:decoration-1 group-hover:underline-offset-4">
        {page.title}
      </strong>
    </Link>
  );
}
