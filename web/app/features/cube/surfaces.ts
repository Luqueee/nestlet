import { CanvasTexture, Mesh, MeshBasicMaterial, PlaneGeometry, SRGBColorSpace } from "three";
export const palette = {
  shell: "#f5f5f1",
  stone: "#e1e2db",
  silver: "#c6cbc8",
  ink: "#292d2b",
  sage: "#8f9e89",
  smoke: "#626a67",
};

export function print(
  width: number,
  height: number,
  paint: (ctx: CanvasRenderingContext2D) => void,
) {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  paint(canvas.getContext("2d")!);
  const map = new CanvasTexture(canvas);
  map.colorSpace = SRGBColorSpace;
  map.anisotropy = 4;
  return new MeshBasicMaterial({ map, transparent: true, depthWrite: false });
}

export interface Surfaces {
  vents: MeshBasicMaterial;
  label(
    material: MeshBasicMaterial,
    width: number,
    height: number,
    x: number,
    y: number,
    z: number,
    side?: boolean,
  ): Mesh;
}

export function createSurfaces(): Surfaces {
  const plane = new PlaneGeometry();
  // Place the printed details just above the surface; the underlying face still casts shadows.
  function label(
    material: MeshBasicMaterial,
    w: number,
    h: number,
    x: number,
    y: number,
    z: number,
    side = false,
  ) {
    const mesh = new Mesh(plane, material);
    mesh.scale.set(w, h, 1);
    mesh.position.set(x, y, z);
    if (side) mesh.rotation.y = Math.PI / 2;
    return mesh;
  }
  const vents = print(512, 96, (ctx) => {
    ctx.fillStyle = palette.smoke;
    for (let i = 0; i < 32; i++) ctx.fillRect(6 + i * 16, 0, 4, 96);
  });
  return { label, vents };
}
