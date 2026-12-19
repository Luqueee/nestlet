import { Link } from "react-router";
import { links } from "../links";

export function Header() {
  return (
    <header
      id="top"
      className="page-width flex h-20 items-center justify-between [view-transition-name:site-header] sm:h-24"
    >
      <Link
        to="/"
        viewTransition
        className="text-[1.65rem] font-semibold tracking-[-0.065em] sm:text-3xl"
      >
        nestlet
      </Link>
      <nav className="flex gap-5 text-sm sm:gap-9 sm:text-base motion-safe:[&_a]:transition-colors [&_a:hover]:text-basalt/65">
        <Link className="hidden lg:inline" to="/#why" viewTransition>
          Why Nestlet?
        </Link>
        <Link className="hidden sm:inline" to="/#inside" viewTransition>
          Inside the box
        </Link>
        <Link className="hidden md:inline" to="/#labs" viewTransition>
          Local labs
        </Link>
        <Link to={links.documentation} viewTransition>
          Documentation
        </Link>
        <a href={links.repository}>
          GitHub <span aria-hidden="true">↗</span>
        </a>
      </nav>
    </header>
  );
}
