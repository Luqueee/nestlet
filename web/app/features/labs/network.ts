import {
  type BufferGeometry,
  CubicBezierCurve3,
  CylinderGeometry,
  Group,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  SphereGeometry,
  TubeGeometry,
  Vector3,
} from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { gsap } from "gsap";
import { pc } from "../cube/mini-pc";
import { createModel, floor, size } from "../cube/model";
import { createStage } from "../cube/scene";
import { createSurfaces, palette, print } from "../cube/surfaces";
import { labs, type Lab } from "./experiments";

export function createNetwork(canvas: HTMLCanvasElement) {
  const context = canvas.getContext("webgl2", { alpha: true, antialias: true });
  if (!context) return;
  const model = new Group();
  const enclosure = createModel();
  model.add(enclosure);
  const stage = createStage(canvas, context, model, size * 0.73);
  const { renderer, camera, scene } = stage;
  renderer.shadowMap.autoUpdate = false;
  renderer.shadowMap.needsUpdate = true;
  const { vents, label } = createSurfaces();
  const front = pc.depth / 2;
  const height = 0.44;
  const depth = pc.depth;
  const originals = [2, 1, 0].map((i) => enclosure.getObjectByName(`mini-pc-${i}`)! as Mesh);
  const nodes = [...originals, ...originals.map((node) => node.clone())];
  model.add(...nodes);
  const stone = nodes[0].material;
  const sw = new Mesh(new RoundedBoxGeometry(pc.width, height, depth, 2, 0.018), stone);
  sw.name = "switch";
  sw.castShadow = sw.receiveShadow = true;
  model.add(sw);
  const spacing = pc.width + 0.08;
  const bankOffset = Math.round((1380 * spacing) / pc.width);
  function faceplate(extra: number) {
    const mark = print(1380 + extra, 220, (ctx) => {
      const { ink, smoke, silver, sage } = palette;
      ctx.lineWidth = 4;
      ctx.strokeStyle = silver;
      ctx.fillStyle = ink;
      ctx.font = "bold 32px sans-serif";
      ctx.fillText("nestlet", 32, 54);
      ctx.font = "20px monospace";
      ctx.fillText(extra ? "SW  ·  32G + 4" : "SW  ·  16G + 4", 1130 + extra, 38);
      ctx.fillText("PoE+", 544, 25);
      ctx.fillStyle = sage;
      ctx.fillRect(48, 132, 19, 19);
      ctx.fillStyle = ink;
      ctx.fillRect(92, 141, 45, 16);
      ctx.fillRect(176, 75, 54, 18);
      ctx.fillStyle = "#b5d1d6";
      ctx.fillRect(87, 186, 168, 7);
      function jack(x: number, y: number) {
        ctx.save();
        ctx.translate(x, y);
        const well = ctx.createLinearGradient(0, -22, 0, 22);
        well.addColorStop(0, ink);
        well.addColorStop(1, smoke);
        ctx.beginPath();
        ctx.roundRect(-30, -23, 60, 46, 5);
        ctx.fillStyle = well;
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = ink;
        ctx.fillRect(-12, -27, 24, 12);
        ctx.fillStyle = "#c8b997";
        for (let pin = 0; pin < 8; pin++) ctx.fillRect(-19 + pin * 5, 10, 3, 9);
        ctx.fillStyle = silver;
        ctx.fillRect(-27, -30, 10, 5);
        ctx.restore();
      }
      jack(203, 142);
      for (const start of extra ? [310, 630, 310 + extra, 630 + extra] : [310, 630]) {
        ctx.strokeRect(start - 40, 34, 296, 145);
        for (let i = 0; i < 4; i++) {
          jack(start + i * 72, 72);
          jack(start + i * 72, 142);
        }
        ctx.fillStyle = "#d6c881";
        ctx.fillRect(start - 39, 186, 294, 7);
      }
      ctx.strokeRect(942 + extra, 94, 384, 86);
      for (let i = 0; i < 4; i++) jack(980 + extra + i * 90, 142);
    });
    sw.add(label(mark, pc.width, height, 0, 0, depth / 2 + 0.001));
    return mark;
  }
  const compact = faceplate(0);
  const expanded = faceplate(bankOffset);
  expanded.opacity = 0;
  sw.add(label(vents, 1.38, 0.21, pc.width / 2 + 0.001, 0, -0.18, true));
  const perforations = print(1024, 560, (ctx) => {
    ctx.fillStyle = palette.smoke;
    for (let y = 5; y < 560; y += 10)
      for (let x = 5 + (y % 20) / 2; x < 1024; x += 10) ctx.fillRect(x, y, 5, 5);
  });
  const grille = label(perforations, pc.width - 0.18, 1.44, 0, height / 2 + 0.001, -0.23);
  grille.rotation.x = -Math.PI / 2;
  sw.add(grille);

  const plastic = new MeshStandardMaterial({ color: palette.smoke, roughness: 0.52 });
  const silver = new MeshStandardMaterial({ color: palette.silver, metalness: 0.18 });
  const black = new MeshStandardMaterial({ color: palette.ink });
  const socket = new RoundedBoxGeometry(0.132, 0.104, 0.018, 2, 0.008);
  const plug = new RoundedBoxGeometry(0.104, 0.078, 0.082, 2, 0.009);
  const boot = new CylinderGeometry(0.027, 0.041, 0.084, 16).rotateX(Math.PI / 2);
  const light = new MeshBasicMaterial({ color: 0xc2ecaf });
  function connector(parent: Group, x: number, y: number, atNode: boolean) {
    const end = new Group();
    // Extend from the socket on the switch, and from the cable tip on the PC.
    const pivot = atNode ? 0.16 : 0;
    end.position.set(x, y, front + pivot);
    const tip = new Mesh(plug, silver);
    tip.position.z = 0.043 - pivot;
    const cuff = new Mesh(boot, plastic);
    cuff.position.z = 0.125 - pivot;
    end.add(tip, cuff);
    parent.add(end);
    return end;
  }
  const badges = nodes.map((_, index) => {
    const plate = print(240, 144, (ctx) => {
      ctx.fillStyle = palette.stone;
      ctx.fillRect(0, 0, 240, 144);
      ctx.fillStyle = palette.ink;
      ctx.beginPath();
      ctx.roundRect(6, 6, 228, 132, 16);
      ctx.fill();
      ctx.fillStyle = palette.shell;
      ctx.font = "bold 110px monospace";
      ctx.textAlign = "center";
      ctx.fillText(`0${index + 1}`, 120, 111);
    });
    const badge = label(plate, 0.49, 0.294, 1.04, 0, front + 0.006);
    badge.renderOrder = 2;
    badge.visible = false;
    model.add(badge);
    return { badge, plate };
  });
  const lamp = new SphereGeometry(0.03, 12, 8);
  const lamps = nodes.map((node) => {
    const led = new Mesh(lamp, new MeshBasicMaterial({ color: palette.sage }));
    led.position.set((88 / 1200 - 0.5) * (pc.width - 2 * pc.radius), 0, front + 0.002);
    led.scale.z = 0.25;
    const jack = new Mesh(socket, black);
    jack.position.set(-0.165, 0, front + 0.012);
    node.add(led, jack);
    return led;
  });
  // Each tray needs independent materials while it leaves the rack.
  const power = nodes.map((node, id) => {
    const surfaces = [node, ...node.children]
      .filter(
        (part): part is Mesh<BufferGeometry, MeshStandardMaterial | MeshBasicMaterial> =>
          part instanceof Mesh &&
          (part.material instanceof MeshStandardMaterial ||
            part.material instanceof MeshBasicMaterial),
      )
      .map((part) => {
        const material = part === lamps[id] ? part.material : part.material.clone();
        material.transparent = true;
        if (part !== node) part.renderOrder = 1;
        part.material = material;
        return { material, base: material.color.clone() };
      });
    const state = { brightness: 1 };
    return {
      state,
      update() {
        for (const { material, base } of surfaces) {
          if (material !== lamps[id].material)
            material.color.copy(base).multiplyScalar(state.brightness);
        }
      },
      slide() {
        // Fade only at the outer end of the rails; the rigid chassis never scales.
        const alpha = gsap.utils.clamp(0, 1, (depth - node.position.z) / (depth * 0.55));
        for (const { material } of surfaces) material.opacity = alpha;
        const marker = badges.find(({ badge }) => badge.visible && badge.parent === node);
        if (marker) marker.plate.opacity = alpha;
      },
    };
  });
  const pulse = new Mesh(new SphereGeometry(0.047, 14, 10), light);
  pulse.visible = false;
  model.add(pulse);
  camera.position.set(3.1, 3.05, 9);
  camera.lookAt(0, 0, 0);
  function topology(lab: Lab) {
    const wide = lab.nodes.length === 6;
    const below = wide ? 1 : lab.nodes.length - 1;
    const switchY = floor + below * pc.height + height / 2;
    const switchScale = wide ? 1 + spacing / pc.width : 1;
    const width = wide ? 1 + spacing / size : 1;
    const positions = nodes.map((_, id) => {
      const row = lab.nodes.findIndex((n) => n === id);
      if (row < 0) return null;
      const slot = wide ? 2 - Math.floor(row / 2) : below - row;
      return new Vector3(
        wide ? ((row % 2) - 0.5) * spacing : 0,
        floor + (slot + 0.5) * pc.height + (slot >= below ? height : 0),
        0,
      );
    });
    const leads = new Group();
    leads.visible = false;
    model.add(leads);
    const segments = 120;
    const cables = positions.map((position, id) => {
      if (!position) return null;
      // Use adjacent ports on each side of the wide faceplate, with the longest lead outside.
      const column = wide ? [702, 630, 630][id % 3] : [702, 702, 630, 774][id];
      const row = position.y > switchY ? 72 : 142;
      const x = position.x + pc.width * (column / 1380 - 0.5);
      const sourceY = switchY - height * (row / 220 - 0.5);
      const end = position.x - 0.165;
      const y = position.y;
      const socketEnd = connector(leads, x, sourceY, false);
      const machineEnd = connector(leads, end, y, true);
      const tip = front + 0.16;
      const bow = tip + 0.23 + Math.hypot(y - sourceY, end - x) * 0.43;
      const curve = new CubicBezierCurve3(
        new Vector3(x, sourceY, tip),
        new Vector3(x, sourceY, bow),
        new Vector3(end, y, bow),
        new Vector3(end, y, tip),
      );
      const cable = new Mesh(new TubeGeometry(curve, segments, 0.024, 10, false), plastic);
      cable.castShadow = true;
      leads.add(cable);
      const delay = lab.nodes.findIndex((n) => n === id) * 0.065;
      const span = 1 - (lab.nodes.length - 1) * 0.065;
      const clamp = gsap.utils.clamp(0, 1);
      return {
        curve,
        extend(progress: number) {
          const t = clamp((progress - delay) / span);
          socketEnd.scale.setScalar(clamp(t / 0.16));
          machineEnd.scale.setScalar(clamp((t - 0.84) / 0.16));
          const drawn = Math.round(clamp((t - 0.16) / 0.68) * segments);
          cable.geometry.setDrawRange(0, drawn * 10 * 6);
        },
      };
    });
    function connect(progress: number) {
      leads.visible = progress > 0;
      for (const cable of cables) cable?.extend(progress);
    }
    return { wide, positions, width, switchScale, switchY, cables, connect, zoom: wide ? 0.68 : 1 };
  }

  const layouts = new Map(labs.map((lab) => [lab.name, topology(lab)]));
  let current: ReturnType<typeof topology> | undefined;
  let animation: gsap.core.Timeline | undefined;
  const clock = { connection: 0, time: 0 };
  function render() {
    renderer.render(scene, camera);
  }
  function resize() {
    const pixels = Math.min(
      1536,
      Math.round(canvas.clientWidth * Math.max(2, window.devicePixelRatio)),
    );
    if (!pixels || pixels === canvas.width) return;
    renderer.setSize(pixels, pixels, false);
    render();
  }
  const observer = new ResizeObserver(resize);
  observer.observe(canvas);

  function play(lab: Lab, active: boolean) {
    animation?.kill();
    const target = layouts.get(lab.name)!;
    const change = current !== target || clock.connection !== 1;
    const timeline = gsap.timeline({ onUpdate: render });
    animation = timeline;
    pulse.visible = false;
    const offline = active ? lab.offline : null;
    lamps.forEach((lamp, id) => {
      lamp.material.color.set(offline === id ? palette.ink : palette.sage);
    });
    renderer.shadowMap.autoUpdate = change;
    if (change) {
      const previous = current;
      if (previous && clock.connection > 0) {
        timeline.to(clock, {
          connection: 0,
          duration: 0.44,
          ease: "sine.inOut",
          onUpdate: () => previous.connect(clock.connection),
        });
      }
      const release = timeline.duration();
      const travel = previous ? 0.54 : 0;
      const duration = previous ? 0.68 : 0;
      // A tray that changes sides of the switch must clear it before the rack moves.
      const trays = nodes.map((node, id) => {
        const dest = target.positions[id];
        const crosses = dest && node.position.y > sw.position.y !== dest.y > target.switchY;
        const remove = previous && node.visible && (!dest || crosses || node.position.z > 0);
        if (remove) {
          timeline.to(
            node.position,
            { z: depth, duration: travel, ease: "power2.in", onUpdate: power[id].slide },
            release,
          );
        }
        return { node, dest, insert: previous && dest && (!node.visible || remove) };
      });
      const start = timeline.duration();
      timeline.call(
        () => {
          current = target;
          badges.forEach(({ badge }, row) => {
            const id = lab.nodes[row];
            badge.visible = id !== undefined;
            if (id !== undefined) nodes[id].add(badge);
          });
          trays.forEach(({ node, dest, insert }, id) => {
            node.visible = !!dest;
            if (insert && dest) node.position.set(dest.x, dest.y, depth);
            power[id].slide();
          });
        },
        [],
        start,
      );
      timeline.to(enclosure.scale, { x: target.width, duration, ease: "power2.inOut" }, start);
      timeline.to(sw.position, { y: target.switchY, duration, ease: "power2.inOut" }, start);
      timeline.to(sw.scale, { x: target.switchScale, duration, ease: "power2.inOut" }, start);
      timeline.to(compact, { opacity: target.wide ? 0 : 1, duration }, start);
      timeline.to(expanded, { opacity: target.wide ? 1 : 0, duration }, start);
      timeline.to(
        camera,
        {
          zoom: target.zoom,
          duration,
          ease: "power2.inOut",
          onUpdate: () => camera.updateProjectionMatrix(),
        },
        start,
      );
      trays.forEach(({ node, dest, insert }, id) => {
        if (!dest) return;
        if (insert) {
          timeline.to(
            node.position,
            { z: 0, duration: travel, ease: "power2.out", onUpdate: power[id].slide },
            start + duration,
          );
        } else {
          timeline.to(
            node.position,
            { x: dest.x, y: dest.y, duration, ease: "power2.inOut" },
            start,
          );
        }
      });
      timeline.to(clock, {
        connection: 1,
        duration: previous ? 0.74 : 0,
        ease: "sine.inOut",
        onUpdate: () => target.connect(clock.connection),
      });
    }
    const routes = active ? lab.experiment : lab.routes;
    clock.time = 0;
    timeline.call(() => {
      renderer.shadowMap.autoUpdate = false;
      renderer.shadowMap.needsUpdate = true;
    });
    power.forEach((unit, id) => {
      const brightness = id === offline ? 0.34 : 1;
      if (unit.state.brightness !== brightness) {
        timeline.to(
          unit.state,
          { brightness, duration: 0.4, ease: "sine.inOut", onUpdate: unit.update },
          0,
        );
      }
    });
    timeline.to(clock, {
      time: routes.length,
      duration: routes.length * 1.1,
      ease: "none",
      onUpdate() {
        const t = clock.time % 1;
        const [from, to] = routes[Math.floor(clock.time) % routes.length];
        pulse.visible = t < 0.44 || (t > 0.5 && t < 0.94);
        if (pulse.visible) {
          const source = t < 0.44;
          target.cables[source ? from : to]!.curve.getPointAt(
            source ? 1 - t / 0.44 : (t - 0.5) / 0.44,
            pulse.position,
          );
        }
      },
      onComplete() {
        pulse.visible = false;
      },
    });
    renderer.shadowMap.needsUpdate = true;
    resize();
  }
  return {
    play,
    pause() {
      animation?.pause();
    },
    dispose() {
      animation?.kill();
      observer.disconnect();
      stage.dispose();
    },
  };
}
