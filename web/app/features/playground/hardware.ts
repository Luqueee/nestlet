import { gsap } from "gsap";
import { Group, Mesh, Vector3, type Material } from "three";
import { pc } from "../cube/mini-pc";
import { createModel, floor } from "../cube/model";
import { createStage } from "../cube/scene";

export function mountHardware(
  canvas: HTMLCanvasElement,
  button: HTMLButtonElement,
  powered: boolean,
) {
  const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
  if (!context) return;
  const enclosure = createModel();
  const machine = enclosure.getObjectByName("mini-pc-0")!;
  const model = new Group();
  model.add(enclosure, machine);
  enclosure.getObjectByName("mini-pc-1")!.visible = false;
  enclosure.getObjectByName("mini-pc-2")!.visible = false;
  const panels = new Set<Material>();
  for (const part of enclosure.children) {
    if (part instanceof Mesh) {
      part.material.transparent = true;
      panels.add(part.material);
    }
  }
  const stage = createStage(canvas, context, model, 1);
  const { renderer, camera, scene } = stage;
  const motion = matchMedia("(prefers-reduced-motion: reduce)");
  const state = { progress: Number(powered) };
  const point = new Vector3();
  const centerY = floor + pc.height / 2;
  let width = 0,
    height = 0;

  function draw() {
    const t = state.progress;
    const mobile = width < 768;
    const mix = gsap.utils.interpolate;
    const pixels = mix(
      mobile ? Math.min(width * 0.53, 224) : width * 0.395,
      mobile ? Math.min(width * 0.135, 52) : Math.min(width * 0.089, height * 0.137),
      t,
    );
    const x = mix(
      mobile ? Math.min(width * 0.91, width / 2 + 170) : width * 0.73,
      width * (mobile ? 0.5 : 0.755),
      t,
    );
    const y = mix(height * (mobile ? 0.81 : 0.77), height * (mobile ? 0.815 : 0.49), t);
    const azimuth = mix(0.275, 0.36, t);
    camera.position.set(
      9 * Math.sin(azimuth),
      9 * mix(mobile ? 0.2 : 0.12, 0.32, t),
      9 * Math.cos(azimuth),
    );
    camera.lookAt(0, 0, 0);
    camera.left = -x / pixels;
    camera.right = (width - x) / pixels;
    camera.top = y / pixels;
    camera.bottom = (y - height) / pixels;
    camera.updateProjectionMatrix();
    machine.position.y = centerY * t;
    enclosure.visible = t > 0.76;
    if (enclosure.visible) for (const material of panels) material.opacity = (t - 0.76) / 0.24;
    renderer.render(scene, camera);
    // The power circle is centered at (88, 90) on the 1200 × 180 fascia texture.
    point
      .set((88 / 1200 - 0.5) * (pc.width - 2 * pc.radius), machine.position.y, pc.depth / 2 + 0.001)
      .project(camera);
    button.style.left = `${((point.x + 1) * width) / 2}px`;
    button.style.top = `${((1 - point.y) * height) / 2}px`;
    button.style.setProperty("--diameter", `${Math.max(17, pixels * 0.187)}px`);
  }
  function resize() {
    ({ width, height } = canvas.getBoundingClientRect());
    if (!width || !height) return;
    const ratio = Math.min(Math.max(2, window.devicePixelRatio), 3200 / Math.max(width, height));
    const w = Math.round(width * ratio);
    const h = Math.round(height * ratio);
    if (canvas.width !== w || canvas.height !== h) renderer.setSize(w, h, false);
    draw();
  }
  function settle() {
    if (motion.matches) gsap.getTweensOf(state).forEach((tween) => tween.progress(1));
  }
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  window.addEventListener("resize", resize);
  motion.addEventListener("change", settle);
  resize();
  return {
    power(on: boolean) {
      gsap.to(state, {
        progress: Number(on),
        duration: motion.matches ? 0 : 1.15,
        ease: "power3.inOut",
        overwrite: true,
        onUpdate: draw,
      });
    },
    dispose() {
      observer.disconnect();
      window.removeEventListener("resize", resize);
      motion.removeEventListener("change", settle);
      gsap.killTweensOf(state);
      stage.dispose();
    },
  };
}
