import { BoxGeometry, Group, Mesh, MeshBasicMaterial, MeshStandardMaterial } from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { gsap } from "gsap";
import { addDetails, pc } from "../cube/mini-pc";
import { createStage } from "../cube/scene";
import { createSurfaces, palette } from "../cube/surfaces";

export const services = [
  ["API", "Node.js"],
  ["Database", "PostgreSQL"],
  ["Cache", "Redis"],
] as const;
const extent = 2.72;
const elevation = Math.PI / 14;
const gap = 0.84;
const base = -1.84;
const rim = pc.height - 0.07;
const thickness = 0.09;

// The labels and camera share the same orthographic scale, including in the still.
export function labelTop(index: number) {
  const y = base + rim + (services.length - index) * gap;
  return `${50 - (y * Math.cos(elevation) * 50) / extent}%`;
}

export function createMachine(
  canvas: HTMLCanvasElement,
  context: WebGL2RenderingContext,
  labels: HTMLCollection,
) {
  const model = new Group();
  const surfaces = createSurfaces();
  const stage = createStage(canvas, context, model, extent);
  const { camera, renderer, scene } = stage;
  stage.light.shadow.intensity = 0.55;
  const plate = new RoundedBoxGeometry(1.58, thickness, 1.16, 2, 0.022);
  const metal = new MeshStandardMaterial({
    color: palette.stone,
    metalness: 0.13,
    roughness: 0.55,
  });
  const graphite = new MeshStandardMaterial({ color: palette.ink });
  const board = new MeshStandardMaterial({ color: 0x435e53 });
  const contacts = new MeshStandardMaterial({ color: 0xc2b58b, metalness: 0.4 });
  const block = new BoxGeometry();
  function part(
    parent: Group,
    material: MeshStandardMaterial,
    x: number,
    y: number,
    z: number,
    w: number,
    h: number,
    d: number,
  ) {
    const piece = new Mesh(block, material);
    piece.scale.set(w, h, d);
    piece.position.set(x, y, z);
    piece.receiveShadow = true;
    parent.add(piece);
  }
  const bay = new Group();
  model.add(bay);
  addDetails(bay, surfaces, rim, rim / 2);
  part(bay, board, 0, 0.015, 0, 2.65, 0.03, 2.54);
  for (const side of [-1, 1]) {
    part(bay, metal, side * 1.345, rim / 2, 0, 0.07, rim, pc.depth);
    part(bay, metal, 0, rim / 2, side * 1.285, 2.62, rim, 0.07);
    for (let i = 0; i < 5; i++) {
      part(bay, graphite, side * 1.06, 0.08, -0.83 + i * 0.41, 0.3, 0.1, 0.29);
      part(bay, contacts, side * 0.85, 0.04, -0.83 + i * 0.41, 0.055, 0.02, 0.22);
    }
  }
  for (let i = 0; i < 18; i++) {
    part(bay, contacts, -0.68 + i * 0.08, 0.05, 0.79, 0.036, 0.035, 0.25);
    part(bay, graphite, -0.68 + i * 0.08, 0.1, -0.88, 0.04, 0.14, 0.4);
  }
  part(bay, graphite, 0, 0.04, 0, 1.63, 0.02, 1.21);
  const guides = new Group();
  guides.position.y = rim;
  bay.add(guides);
  const glass = new MeshStandardMaterial({
    color: palette.silver,
    transparent: true,
    opacity: 0.48,
    depthWrite: false,
  });
  for (const x of [-1.32, 1.32]) {
    for (const z of [-1.26, 1.26]) part(guides, glass, x, 0.5, z, 0.018, 1, 0.018);
  }
  const lid = new Mesh(new RoundedBoxGeometry(pc.width, 0.07, pc.depth, 3, 0.03), metal);
  const grille = surfaces.label(surfaces.vents, 1.4, 0.42, -0.28, 0.036, 0.63);
  grille.rotation.x = -Math.PI / 2;
  lid.add(grille);
  bay.add(lid);
  const diode = new RoundedBoxGeometry(0.14, 0.032, 0.018, 2, 0.008);
  const panels = services.map(() => {
    const tray = new Mesh(plate, metal);
    tray.receiveShadow = tray.castShadow = true;
    const vents = surfaces.label(surfaces.vents, 0.86, 0.28, -0.16, thickness / 2 + 0.001, 0.21);
    vents.rotation.x = -Math.PI / 2;
    const led = new Mesh(diode, new MeshBasicMaterial({ color: palette.smoke }));
    led.position.set(-0.58, 0, 0.58);
    tray.add(vents, led);
    bay.add(tray);
    return { tray, led, brightness: -1 };
  });
  const ease = gsap.parseEase("sine.inOut");
  const clamp = gsap.utils.clamp(0, 1);
  function draw(progress: number) {
    const open = ease(clamp(progress / 0.48));
    const extract = ease(clamp((progress - 0.48) / 0.52));
    const angle = ((18 + 9 * open) * Math.PI) / 180;
    const pitch = elevation + 0.22 * (1 - extract);
    camera.position.set(9 * Math.sin(angle), 9 * Math.tan(pitch), 9 * Math.cos(angle));
    camera.lookAt(0, 0, 0);
    const travel = (services.length + 1) * gap * open;
    bay.position.y = -pc.height / 2 + (base + pc.height / 2) * open;
    guides.visible = travel > 0;
    guides.scale.y = travel;
    lid.position.y = rim + 0.035 + travel;
    panels.forEach((panel, index) => {
      const { tray, led } = panel;
      const level = panels.length - index;
      const lift = ease(clamp((progress - 0.48 - index * 0.075) / 0.37));
      const slot = 0.05 + (level - 0.5) * thickness;
      tray.position.y = slot + lift * (rim + level * gap - slot);
      const active = clamp((lift - 0.64) / 0.36);
      if (panel.brightness === active) return;
      panel.brightness = active;
      led.material.color.setRGB(0.08 + 0.52 * active, 0.12 + 0.8 * active, 0.1 + 0.42 * active);
      const label = labels[index] as HTMLElement;
      label.style.opacity = String(active);
      label.style.transform = `translateX(${(1 - active) * 12}px)`;
    });
    renderer.render(scene, camera);
  }
  return { draw, renderer, dispose: stage.dispose };
}
