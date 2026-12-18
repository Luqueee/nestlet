import {
  DirectionalLight,
  HemisphereLight,
  InstancedMesh,
  Mesh,
  OrthographicCamera,
  PCFShadowMap,
  Scene,
  WebGLRenderer,
  type Group,
  type Material,
  type Texture,
} from "three";
import { gsap } from "gsap";
import { createModel, size } from "./model";

export function createStage(
  canvas: HTMLCanvasElement,
  context: WebGL2RenderingContext,
  model: Group,
  extent: number,
) {
  const renderer = new WebGLRenderer({ canvas, context, alpha: true });
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = PCFShadowMap;
  const scene = new Scene();
  const camera = new OrthographicCamera(-extent, extent, extent, -extent, 0.1, 24);
  const light = new DirectionalLight(0xfffdf5, 1.65);
  light.position.set(3, 7, 6);
  light.castShadow = true;
  light.shadow.mapSize.set(1024, 1024);
  light.shadow.normalBias = 0.012;
  light.shadow.bias = -0.00015;
  light.shadow.radius = 3;
  scene.add(model, new HemisphereLight(0xffffff, 0xe4e9e2, 1.95), light);

  function dispose() {
    const resources = new Set<{ dispose(): void }>();
    model.traverse((object) => {
      if (!(object instanceof Mesh)) return;
      if (object instanceof InstancedMesh) resources.add(object);
      resources.add(object.geometry);
      const material: Material & { map?: Texture } = object.material;
      resources.add(material);
      if (material.map) resources.add(material.map);
    });
    for (const resource of resources) resource.dispose();
    light.dispose();
    renderer.dispose();
  }
  return { renderer, scene, camera, light, dispose };
}

export function mountScene(canvas: HTMLCanvasElement) {
  const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
  if (!context) return;
  const stage = createStage(canvas, context, createModel(), size * 0.79);
  const { renderer, scene, camera } = stage;
  // Only the camera moves in the hero.
  renderer.shadowMap.autoUpdate = false;
  renderer.shadowMap.needsUpdate = true;
  const offset = { x: 0, y: 0 };

  function render() {
    const angle = ((20 + offset.x) * Math.PI) / 180;
    const elevation = Math.atan2(3.2, 9) + (offset.y * Math.PI) / 180;
    camera.position.set(9 * Math.sin(angle), 9 * Math.tan(elevation), 9 * Math.cos(angle));
    camera.lookAt(0, 0, 0);
    renderer.render(scene, camera);
  }

  function tilt(x: number, y: number) {
    gsap.to(offset, {
      x,
      y,
      duration: 0.65,
      ease: "power3.out",
      overwrite: true,
      onUpdate: render,
    });
  }

  function pause() {
    gsap.killTweensOf(offset);
  }

  function center(event: Event) {
    if (event instanceof PointerEvent && event.pointerType !== "mouse") return;
    if (offset.x || offset.y) tilt(0, 0);
    else pause();
  }

  function follow(event: PointerEvent) {
    if (event.pointerType !== "mouse" || event.buttons) return;
    tilt(
      (0.5 - event.clientX / window.innerWidth) * 6,
      (event.clientY / window.innerHeight - 0.5) * 3.2,
    );
  }

  const visibility = new IntersectionObserver(([entry]) => {
    if (entry.isIntersecting) {
      window.addEventListener("pointermove", follow);
    } else {
      window.removeEventListener("pointermove", follow);
      pause();
    }
  });
  visibility.observe(canvas);
  window.addEventListener("pointerdown", pause);
  window.addEventListener("blur", center);
  document.documentElement.addEventListener("pointerleave", center);

  function resize() {
    // Supersample fine grille details at 1x, but cap the GPU cost on dense displays.
    const ratio = Math.max(2, window.devicePixelRatio);
    const pixels = Math.min(1536, Math.round(canvas.getBoundingClientRect().width * ratio));
    if (pixels !== canvas.width || pixels !== canvas.height) {
      renderer.setSize(pixels, pixels, false);
    }
    render();
  }
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);
  window.addEventListener("resize", resize);
  resize();

  function dispose() {
    pause();
    window.removeEventListener("pointerdown", pause);
    window.removeEventListener("pointermove", follow);
    window.removeEventListener("blur", center);
    document.documentElement.removeEventListener("pointerleave", center);
    window.removeEventListener("resize", resize);
    observer.disconnect();
    visibility.disconnect();
    stage.dispose();
  }
  return dispose;
}
