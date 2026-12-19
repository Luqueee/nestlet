import { useEffect, useRef, useState } from "react";
import { gsap } from "gsap";
import { ScrollTrigger } from "gsap/ScrollTrigger";
import { createStack, pc } from "../cube/mini-pc";
import { createStage } from "../cube/scene";
import { createSurfaces } from "../cube/surfaces";

export function Stack() {
  const surface = useRef<HTMLCanvasElement>(null);
  const [still, setStill] = useState(false);

  useEffect(() => {
    gsap.registerPlugin(ScrollTrigger);
    const canvas = surface.current!;
    const media = gsap.matchMedia();
    media.add("(prefers-reduced-motion: reduce)", () => setStill(true));
    media.add("(prefers-reduced-motion: no-preference)", () => {
      const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
      if (!context) return setStill(true);
      setStill(false);
      const model = createStack(-1.5 * pc.height, createSurfaces());
      const stage = createStage(canvas, context, model, 1.84);
      const { camera, renderer, scene } = stage;
      camera.position.set(0, 2.7, 10);
      camera.lookAt(0, 0, 0);
      camera.top = 1.15;
      camera.bottom = -1.15;
      camera.updateProjectionMatrix();
      const draw = () => renderer.render(scene, camera);
      const resize = new ResizeObserver(() => {
        const width = Math.min(2560, canvas.clientWidth * Math.max(2, window.devicePixelRatio));
        renderer.setSize(width, (width * 5) / 8, false);
        draw();
      });
      resize.observe(canvas);
      gsap.fromTo(
        model.rotation,
        { y: -0.46 },
        {
          y: -0.36,
          ease: "none",
          onUpdate: draw,
          scrollTrigger: { trigger: canvas, start: "top bottom", end: "bottom top", scrub: true },
        },
      );
      return () => {
        resize.disconnect();
        stage.dispose();
      };
    });
    function lost() {
      media.revert();
      setStill(true);
    }
    canvas.addEventListener("webglcontextlost", lost);
    return () => {
      canvas.removeEventListener("webglcontextlost", lost);
      media.revert();
    };
  }, []);

  return (
    <div
      aria-hidden="true"
      className="relative mt-8 -mb-[12%] aspect-[8/5] w-[132%] md:absolute md:top-[12%] md:left-[45%] md:m-0 md:w-[82%]"
    >
      <canvas ref={surface} className="block size-full" />
      {still && <img src="/why.webp" alt="" className="absolute inset-0 size-full" />}
    </div>
  );
}
