import { useEffect, useRef } from "react";
import { gsap } from "gsap";
import { createMachine, labelTop, services } from "./machine";

export function Inside() {
  const section = useRef<HTMLElement>(null);
  const surface = useRef<HTMLCanvasElement>(null);
  const labels = useRef<HTMLUListElement>(null);
  useEffect(() => {
    const root = section.current!;
    const canvas = surface.current!;
    const list = labels.current!;
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let cleanup: (() => void) | undefined;
    function stop() {
      cleanup?.();
      cleanup = undefined;
      delete root.dataset.interactive;
      gsap.set(list.children, { clearProps: "transform,opacity" });
    }
    function start() {
      stop();
      if (motion.matches) return;
      const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
      if (!context) return;
      const machine = createMachine(canvas, context, list.children);
      root.dataset.interactive = "true";
      const stage = root.firstElementChild as HTMLElement;
      const playhead = { progress: 0 };
      const glide = gsap.quickTo(playhead, "progress", {
        duration: 0.42,
        ease: "power2.out",
        onUpdate: () => machine.draw(playhead.progress),
      });
      let distance = 0;
      let target = 0;
      function scrollProgress() {
        return distance > 0
          ? gsap.utils.clamp(0, 1, -root.getBoundingClientRect().top / distance)
          : 1;
      }
      function update() {
        const next = scrollProgress();
        if (next === target) return;
        target = next;
        glide(target, playhead.progress);
      }
      function resize() {
        // On short screens let the copy scroll past before pinning the machine.
        stage.style.top = `${Math.min(0, window.innerHeight - stage.offsetHeight)}px`;
        const pixels = Math.min(
          1536,
          Math.round(canvas.clientWidth * Math.max(2, window.devicePixelRatio)),
        );
        if (pixels !== canvas.width) {
          machine.renderer.setSize(pixels, pixels, false);
        }
        distance = root.offsetHeight - stage.clientHeight;
        glide.tween.pause();
        target = scrollProgress();
        playhead.progress = target;
        machine.draw(target);
      }
      const observer = new ResizeObserver(resize);
      observer.observe(canvas);
      observer.observe(root);
      window.addEventListener("resize", resize);
      window.addEventListener("scroll", update, { passive: true });
      resize();
      cleanup = () => {
        window.removeEventListener("scroll", update);
        observer.disconnect();
        window.removeEventListener("resize", resize);
        stage.style.removeProperty("top");
        glide.tween.kill();
        machine.dispose();
      };
    }
    start();
    motion.addEventListener("change", start);
    canvas.addEventListener("webglcontextlost", stop);
    return () => {
      motion.removeEventListener("change", start);
      canvas.removeEventListener("webglcontextlost", stop);
      stop();
    };
  }, []);
  return (
    <section
      id="inside"
      ref={section}
      className="group bg-[#202522] text-fog data-interactive:after:block data-interactive:after:h-[105svh]"
    >
      <div className="sticky top-0 flex min-h-svh items-center bg-[radial-gradient(ellipse_at_60%_58%,#36423c,transparent_64%)]">
        <div className="page-width grid items-center gap-4 py-6 lg:grid-cols-[36%_1fr] lg:gap-10">
          <div className="mx-auto w-full max-w-[32rem]">
            <p className="mb-5 font-mono text-xs tracking-normal text-stone-light lg:mb-10 lg:text-sm">
              Inside the box &nbsp; / &nbsp; Docker Compose
            </p>
            <h2 className="section-title">
              One box.
              <br />
              Three containers.
            </h2>
            <p className="mt-5 max-w-[36ch] text-base text-stone-light lg:mt-8 lg:text-xl">
              Give your agent a Linux machine configured for your project. Its own Docker engine
              could run the API, database and cache together.
            </p>
          </div>
          <div className="relative mx-auto w-full max-w-[min(58svh,35rem)] lg:max-w-[min(110svh,54rem)]">
            <div className="relative aspect-square w-[76%]">
              <canvas
                ref={surface}
                aria-hidden="true"
                className="absolute inset-0 hidden size-full group-data-interactive:block"
              />
              <img
                className="absolute inset-0 size-full group-data-interactive:hidden"
                src="/inside.webp"
                alt=""
                loading="lazy"
              />
            </div>
            <ul ref={labels} aria-label="Services inside the mini PC">
              {services.map(([name, tool], i) => (
                <li
                  key={name}
                  style={{ top: labelTop(i) }}
                  className="absolute left-[76%] flex w-[24%] -translate-y-1/2 flex-col text-sm sm:text-xl before:absolute before:top-1/2 before:right-[calc(100%+0.6rem)] before:h-px before:w-[95%] before:bg-stone-light/55"
                >
                  {name}
                  <span className="font-mono text-[11px] tracking-normal text-stone-light/80 sm:text-sm">
                    {tool}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        </div>
      </div>
    </section>
  );
}
