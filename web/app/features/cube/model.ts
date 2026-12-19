import { BoxGeometry, Group, InstancedMesh, Matrix4, Mesh, MeshStandardMaterial } from "three";
import { createStack } from "./mini-pc";
import { createSurfaces, palette, print } from "./surfaces";

// Model units are shared by the enclosure, the stack and the camera.
export const size = 3.4;
const base = 0.22;
export const floor = -size / 2 + base;
const rail = 0.09;

export function createModel() {
  const model = new Group();
  const half = size / 2;
  const shell = new MeshStandardMaterial({ color: palette.shell, roughness: 0.78 });
  const metal = new MeshStandardMaterial({ color: palette.silver, roughness: 0.7 });
  const box = new BoxGeometry();
  const surfaces = createSurfaces();
  const { label, vents } = surfaces;
  function panel(
    w: number,
    h: number,
    d: number,
    x: number,
    y: number,
    z: number,
    material = shell,
  ) {
    const mesh = new Mesh(box, material);
    mesh.scale.set(w, h, d);
    mesh.position.set(x, y, z);
    mesh.receiveShadow = true;
    model.add(mesh);
  }
  const indicator = print(1024, 64, (ctx) => {
    ctx.fillStyle = palette.sage;
    ctx.beginPath();
    ctx.arc(956, 32, 8, 0, Math.PI * 2);
    ctx.fill();
  });
  panel(size, base, size, 0, -half + base / 2, 0);
  model.add(label(indicator, size, base, 0, -half + base / 2, half + 0.001));
  model.add(label(vents, 2.42, 0.112, half + 0.001, -half + base / 2, 0, true));

  const span = size - rail;
  const upright = span - base;
  const edge = span / 2;
  panel(rail, size - base, size, -edge, base / 2, 0);
  panel(span, size - base, rail, rail / 2, base / 2, -edge);
  panel(rail, upright, rail, edge, floor + upright / 2, edge);
  panel(span, rail, rail, rail / 2, edge, edge);
  panel(rail, rail, size - 2 * rail, edge, edge, 0);
  model.add(label(vents, 1.52, 1.12, -half + rail + 0.001, 0.49, 0.03, true));

  const back = -half + rail;
  panel(2.78, 1.64, 0.055, 0, 0.59, back + 0.028, metal);
  const blinds = new InstancedMesh(box, shell, 9);
  for (let i = 0; i < blinds.count; i++) {
    const matrix = new Matrix4().makeScale(2.62, 0.153, 0.036);
    matrix.premultiply(new Matrix4().makeRotationX(0.18));
    blinds.setMatrixAt(i, matrix.setPosition(0, 0.59 + (i - 4) * 0.166, back + 0.088));
  }
  blinds.receiveShadow = true;
  model.add(blinds);

  model.add(createStack(floor, surfaces));
  return model;
}
