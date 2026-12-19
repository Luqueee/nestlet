import { useEffect, useEffectEvent, useRef, useState } from "react";
import { createNetwork } from "./network";
import { labs } from "./experiments";

export function Labs() {
  const [selected, setSelected] = useState(0);
  const [run, setRun] = useState(0);
  const lab = labs[selected];
  const surface = useRef<HTMLCanvasElement>(null);
  const network = useRef<ReturnType<typeof createNetwork>>(undefined);
  const inView = useRef(false);
  const play = useEffectEvent(() => {
    if (inView.current) network.current?.play(lab, run > 0);
  });
  useEffect(() => {
    play();
  }, [lab, run]);
  useEffect(() => {
    const canvas = surface.current!;
    // Inside reserves its sticky scroll distance during hydration, after native anchor scrolling.
    const anchor =
      location.hash === "#labs"
        ? requestAnimationFrame(() =>
            canvas.closest("section")!.scrollIntoView({ behavior: "instant" }),
          )
        : 0;
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    function stop() {
      network.current?.dispose();
      network.current = undefined;
      canvas.hidden = true;
    }
    function sync() {
      if (motion.matches) return stop();
      if (!inView.current) {
        network.current?.pause();
        return;
      }
      network.current ??= createNetwork(canvas);
      if (network.current) {
        canvas.hidden = false;
        play();
      }
    }
    const observer = new IntersectionObserver(([entry]) => {
      inView.current = entry.isIntersecting;
      sync();
    });
    observer.observe(canvas.parentElement!);
    motion.addEventListener("change", sync);
    canvas.addEventListener("webglcontextlost", stop);
    return () => {
      cancelAnimationFrame(anchor);
      observer.disconnect();
      motion.removeEventListener("change", sync);
      canvas.removeEventListener("webglcontextlost", stop);
      stop();
    };
  }, []);
  return (
    <section id="labs" className="bg-linear-to-br from-[#fcfcfa] via-fog to-stone-light">
      <div className="page-width py-14 lg:py-20">
        <div className="mb-7 flex justify-between font-mono text-xs tracking-normal sm:text-sm">
          <span>Local labs</span>
          <span>Interactive simulation</span>
        </div>
        <h2 className="section-title text-balance">Small machines. Big experiments.</h2>
        <p className="mt-5 max-w-[55ch] text-lg text-basalt/80 sm:text-xl">
          Explore distributed systems on a private network, one experiment at a time.
        </p>
        <fieldset className="mt-7 flex justify-between border-b border-basalt/20 text-xs min-[370px]:text-sm sm:justify-start sm:gap-12 sm:text-lg">
          <legend className="sr-only">Choose an experiment</legend>
          {labs.map(({ name }, i) => (
            <label
              key={name}
              className="cursor-pointer border-b-2 border-transparent py-4 text-basalt/70 transition-colors hover:text-basalt has-checked:border-basalt has-checked:text-basalt has-focus-visible:outline"
            >
              <input
                className="sr-only"
                type="radio"
                name="lab"
                value={name}
                checked={selected === i}
                onChange={() => {
                  setRun(0);
                  setSelected(i);
                }}
              />
              {name}
            </label>
          ))}
        </fieldset>
        <div className="grid items-center gap-5 pt-5 lg:grid-cols-[53%_1fr] lg:gap-[6%] lg:min-h-[40rem]">
          <div
            className="relative mx-auto aspect-square w-full max-w-[40rem]"
            role="img"
            aria-label={lab.layout}
          >
            <div
              className={`absolute inset-x-[10%] h-[16%] rounded-[50%] bg-basalt/15 blur-xl motion-safe:transition-[bottom] motion-safe:delay-300 motion-safe:duration-700 ${lab.nodes.length === 6 ? "bottom-[16%]" : "bottom-[6%]"}`}
            />
            <canvas hidden ref={surface} className="peer absolute inset-0 size-full" />
            <img
              alt=""
              src={run && lab.offline !== null ? lab.offlineImage : lab.image}
              loading="lazy"
              className="absolute inset-0 hidden size-full peer-[[hidden]]:block"
            />
          </div>
          <article className="mx-auto w-full max-w-[34rem]" aria-live="polite">
            <p className="mb-5 font-mono text-sm tracking-normal">
              Experiment &nbsp; 0{selected + 1} / 03
            </p>
            <h3 className="font-display text-5xl leading-none tracking-tight sm:text-6xl">
              {lab.title}
            </h3>
            <p className="mt-4 min-h-[5.25rem] text-lg text-basalt/80">
              {run ? lab.result : lab.description}
            </p>
            <button
              type="button"
              className="my-5 inline-flex cursor-pointer items-center gap-4 rounded-full bg-basalt px-5 py-3 text-fog hover:bg-black"
              onClick={() => setRun(run && lab.offline !== null ? 0 : run + 1)}
            >
              {run ? lab.reset : lab.action}
              <span aria-hidden="true">{run ? "↻" : "→"}</span>
            </button>
            <ol>
              {lab.roles.map((role, i) => (
                <li
                  className="flex items-center gap-3 border-t border-basalt/20 py-3 sm:gap-6"
                  key={role}
                >
                  <span className="rounded-[3px] bg-basalt px-1.5 py-0.5 font-mono text-xs font-medium tracking-normal text-fog">
                    0{i + 1}
                  </span>
                  <span className="font-medium">{role}</span>
                  <span className="ml-auto text-right font-mono text-xs text-basalt/75 sm:text-sm">
                    {(run ? lab.active : lab.idle)[i]}
                  </span>
                </li>
              ))}
            </ol>
          </article>
        </div>
      </div>
    </section>
  );
}
