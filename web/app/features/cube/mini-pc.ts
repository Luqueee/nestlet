import { Group, Mesh, MeshStandardMaterial } from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { palette, print, type Surfaces } from "./surfaces";
export const pc = { width: 2.76, height: 0.48, depth: 2.64, radius: 0.048 };

function fascia() {
  // The playground shows the fascia at full viewport width.
  return print(2400, 360, (ctx) => {
    ctx.scale(2, 2);
    function pill(x: number, y: number, w: number, h: number, color: string, r = h / 2) {
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.roundRect(x, y, w, h, r);
      ctx.fill();
    }
    const { smoke, ink, silver, sage, shell } = palette;
    pill(42, 44, 92, 92, silver);
    pill(46, 48, 84, 84, shell);
    pill(80, 82, 16, 16, sage);
    for (const x of [214, 284]) pill(x, 74, 32, 32, smoke);
    pill(370, 78, 64, 24, smoke);
    pill(374, 84, 56, 10, ink);
    pill(480, 70, 88, 40, silver, 5);
    pill(484, 74, 80, 32, smoke, 3);
    pill(490, 81, 68, 9, ink, 2);
    for (let x = 660; x < 1190; x += 24) {
      for (let y = 12; y < 180; y += 24) pill(x, y, 10, 10, smoke);
    }
  });
}

export function addDetails(
  chassis: Mesh | Group,
  { label, vents }: Surfaces,
  height: number,
  y: number,
) {
  const { width, depth, radius } = pc;
  chassis.add(label(fascia(), width - 2 * radius, height - 2 * radius, 0, y, depth / 2 + 0.001));
  chassis.add(label(vents, 1.4, 0.21, width / 2 + 0.001, y, -0.37, true));
}

function createComputer(surfaces: Surfaces) {
  const stone = new MeshStandardMaterial({
    color: palette.stone,
    roughness: 0.62,
    metalness: 0.04,
  });
  const { width, height, depth, radius } = pc;
  const chassis = new Mesh(new RoundedBoxGeometry(width, height, depth, 3, radius), stone);
  chassis.castShadow = chassis.receiveShadow = true;
  addDetails(chassis, surfaces, height, 0);
  return chassis;
}

export function createStack(floor: number, surfaces: Surfaces) {
  const model = new Group();
  const chassis = createComputer(surfaces);
  const { height } = pc;
  for (let index = 0; index < 3; index++) {
    const computer = chassis.clone();
    computer.name = `mini-pc-${index}`;
    computer.position.y = floor + (index + 0.5) * height;
    model.add(computer);
  }
  return model;
}
