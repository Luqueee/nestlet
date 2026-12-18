import { Link } from "react-router";
import { links } from "../links";

export function Header() {
  return (
    <header id="top" className="page-width flex h-20 items-center justify-between sm:h-24">
      <Link to="/" className="text-[1.65rem] font-semibold tracking-[-0.065em] sm:text-3xl">
        nestlet
      </Link>
      <nav className="flex gap-5 text-sm sm:gap-9 sm:text-base motion-safe:[&_a]:transition-colors [&_a:hover]:text-basalt/65">
        <a className="hidden lg:inline" href="#why">
          Why Nestlet?
        </a>
        <a className="hidden sm:inline" href="#inside">
          Inside the box
        </a>
        <a className="hidden md:inline" href="#labs">
          Local labs
        </a>
        <a href={links.documentation}>Documentation</a>
        <a href={links.repository}>
          GitHub <span aria-hidden="true">↗</span>
        </a>
      </nav>
    </header>
  );
}
