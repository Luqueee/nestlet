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
    <div data-docs className="border-t border-silver lg:grid lg:grid-cols-[276px_minmax(0,1fr)]">
      <aside className="hidden border-r border-stone-light bg-fog px-10 pt-8 pb-12 lg:block">
        <DocsNav current={page.path} />
      </aside>
      <main className="min-w-0 bg-chalk px-5 pt-6 pb-14 sm:px-[4.5%] lg:px-14 lg:pt-8">
        <div className="mx-auto max-w-[1060px] 2xl:max-w-[1200px]">
          <details className="group mb-6 border-b border-stone-light pb-4 lg:hidden">
            <summary className="cursor-pointer list-none text-sm font-medium">
              Docs menu{" "}
              <span className="inline-block group-open:rotate-180" aria-hidden="true">
                ▾
              </span>
            </summary>
            <div className="mt-5">
              <DocsNav current={page.path} />
            </div>
          </details>
          <div className="[view-transition-name:doc-page]">
            <div className="flex items-center gap-2 text-sm text-smoke">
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
            <nav aria-label="Pages" className="mt-12 grid gap-6 sm:grid-cols-2 sm:gap-12">
              {previous ? <Pager page={previous} label="Previous" /> : <div />}
              {next && <Pager page={next} label="Next" end />}
            </nav>
          </div>
        </div>
      </main>
    </div>
  );
}

function DocsNav({ current }: { current: string }) {
  return groups.map((group) => (
    <section
      key={group}
      className="mt-[18px] border-t border-stone-light pt-[21px] first:mt-0 first:border-0 first:pt-0"
    >
      <h2 className="mb-1.5 text-[15px] font-semibold tracking-[-0.02em] text-basalt">{group}</h2>
      <ul>
        {pages
          .filter((page) => page.group === group)
          .map((page) => (
            <li key={page.path}>
              <Link
                to={page.path}
                viewTransition
                aria-current={page.path === current ? "page" : undefined}
                className="block py-1.5 text-[15px] text-smoke hover:text-basalt aria-[current=page]:font-[650] aria-[current=page]:text-shadow"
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
      <strong className="mt-2 block font-display text-[1.875rem] font-normal tracking-[-0.03em] group-hover:underline group-hover:decoration-1 group-hover:underline-offset-4">
        {page.title}
      </strong>
    </Link>
  );
}
