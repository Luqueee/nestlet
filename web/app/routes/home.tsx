import { gsap } from "gsap";
import { useLayoutEffect, useRef } from "react";
import { Link } from "react-router";
import { Cube } from "../features/cube/cube";
import { links } from "../links";
import { Inside } from "../features/inside/inside";
import { Labs } from "../features/labs/labs";
import { Playground } from "../features/playground/playground";
import { Why } from "../features/why/why";

export default function Home() {
  const hero = useRef<HTMLElement>(null);

  useLayoutEffect(() => {
    const media = gsap.matchMedia();
    media.add("(prefers-reduced-motion: no-preference)", () => {
      gsap.from(hero.current!.querySelectorAll(":scope > :not([role='img'])"), {
        opacity: 0,
        y: 8,
        duration: 0.65,
        stagger: 0.075,
        ease: "power3.out",
        clearProps: "transform,opacity",
      });
    });
    return () => media.revert();
  }, []);

  return (
    <>
      <main>
        <section
          ref={hero}
          className="page-width flex min-h-[calc(100svh-5rem)] flex-col items-center justify-center pb-10 text-center sm:min-h-[calc(100svh-6rem)] sm:pb-14"
        >
          <Cube />
          <h1 className="mt-3 font-display text-[clamp(2.6rem,5vw,4.25rem)] leading-[1.05] tracking-[-0.035em]">
            Think inside the box.
          </h1>
          <p className="mt-3 max-w-[32ch] text-base text-basalt/80 sm:max-w-none sm:text-lg">
            Run commands in disposable Linux microVMs on your own computer.
          </p>
          <Link
            className="group mt-6 border-b pb-1 font-medium hover:text-black"
            to={links.quickstart}
            viewTransition
          >
            Try Nestlet locally{" "}
            <span
              className="ml-1 inline-block motion-safe:transition-transform motion-safe:duration-300 motion-safe:group-hover:translate-x-0.5 motion-safe:group-hover:-translate-y-0.5"
              aria-hidden="true"
            >
              ↗
            </span>
          </Link>
        </section>
        <Why />
        <Inside />
        <Labs />
        <Playground />
      </main>
      <footer className="page-width flex items-center justify-between border-t border-basalt/20 py-8 text-sm">
        <a href="#top" className="text-3xl font-semibold tracking-[-0.065em]">
          nestlet
        </a>
        <a href="#top">Back to top ↑</a>
      </footer>
    </>
  );
}
