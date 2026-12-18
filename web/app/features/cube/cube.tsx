// Recreate the WebGL scene when geometry changes during Fast Refresh.
// @refresh reset
import { gsap } from "gsap";
import { useEffect, useRef, useState } from "react";
import { mountScene } from "./scene";

export function Cube() {
  const container = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [still, setStill] = useState(false);

  useEffect(() => {
    const surface = canvas.current!;
    const wrapper = container.current!;
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let dispose: (() => void) | undefined;

    function stop() {
      gsap.killTweensOf(wrapper);
      dispose?.();
      dispose = undefined;
    }

    function showStill() {
      stop();
      setStill(true);
      gsap.set(wrapper, { opacity: 1 });
    }

    function start() {
      if (motion.matches) return showStill();
      dispose = mountScene(surface);
      if (!dispose) return showStill();
      setStill(false);
      gsap.fromTo(wrapper, { opacity: 0 }, { opacity: 1, duration: 1.05, ease: "sine.inOut" });
    }

    start();
    motion.addEventListener("change", start);
    surface.addEventListener("webglcontextlost", showStill);
    return () => {
      motion.removeEventListener("change", start);
      surface.removeEventListener("webglcontextlost", showStill);
      stop();
    };
  }, []);

  return (
    <div
      ref={container}
      role="img"
      aria-label="Three stone-white mini PCs stacked inside an open cube"
      className="pointer-events-none relative aspect-square w-full max-w-[min(64svh,42rem)] select-none opacity-0"
    >
      <div className="absolute inset-x-[10%] bottom-[5%] h-[19%] rounded-[50%] bg-basalt/15 blur-xl" />
      <canvas
        ref={canvas}
        aria-hidden="true"
        className={`absolute inset-0 size-full ${still ? "invisible" : ""}`}
      />
      {still && <img src="/cube.webp" alt="" className="absolute inset-0 size-full" />}
    </div>
  );
}
