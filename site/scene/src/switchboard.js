import * as THREE from "three";
import { FONT, brass, canvasTexture, createKit, metal } from "./kit.js";

/*
  A telephone switchboard on a desk. Every part stands for something OpenVidia does: a cord is a coding tool,
  a socket is a model, a brass key in its lock is a provider key. The page tells it what is plugged where.
*/
export const STATIONS = {
  board: { from: [-0.42, 1.36, 1.74], at: [-0.02, 1.09, -0.02], fov: 42, side: 0.19 },
  cords: { from: [0.62, 1.16, 0.86], at: [0.12, 1.02, 0.0], fov: 42, side: 0.2 },
  keys: { from: [-0.62, 1.2, 0.62], at: [-0.45, 1.05, -0.02], fov: 40, side: 0.2 },
};

const DESK = 0.76;
const PAPER = "#cfc3ab";
const LIVE = new THREE.Color("#2fdc62").multiplyScalar(1.5);
const LOST = new THREE.Color("#ff5236").multiplyScalar(1.7);
const OFF = new THREE.Color("#1d2a20");

const write = (g, text, x, y, size, weight = 600, color = "#1b1712", most = 1e4) => {
  let s = size;
  do g.font = `${weight} ${s}px ${FONT}`; while (g.measureText(text).width > most && (s -= 2) > 12);
  g.fillStyle = color;
  g.fillText(text, x, y);
};

const plate = (big, little) => canvasTexture(640, 176, (g, w, h) => {
  g.fillStyle = PAPER;
  g.fillRect(0, 0, w, h);
  g.strokeStyle = "rgba(60,44,20,.5)";
  g.lineWidth = 5;
  g.strokeRect(9, 9, w - 18, h - 18);
  g.textAlign = "center";
  write(g, big, w / 2, 84, 66, 700, "#1b1712", w - 50);
  write(g, little, w / 2, 144, 46, 600, "#43361f", w - 50);
});

const cloth = (color, thread) => {
  const texture = canvasTexture(64, 64, (g, w, h) => {
    g.fillStyle = color;
    g.fillRect(0, 0, w, h);
    g.strokeStyle = thread;
    g.lineWidth = 9;
    for (let x = -64; x < 128; x += 32) {
      g.beginPath();
      g.moveTo(x, 0);
      g.lineTo(x + 64, 64);
      g.stroke();
    }
  });
  texture.wrapS = texture.wrapT = THREE.RepeatWrapping;
  texture.repeat.set(46, 1);
  return new THREE.MeshStandardMaterial({ map: texture, roughness: 0.92 });
};

function mug(kit, parent, position) {
  const china = new THREE.MeshStandardMaterial({ color: "#d8cfbd", roughness: 0.3 });
  const profile = [[0, 0], [0.036, 0], [0.041, 0.006], [0.042, 0.095], [0.0385, 0.097], [0.0375, 0.09], [0.037, 0.012], [0, 0.01]].map(([x, y]) => new THREE.Vector2(x, y));
  kit.add(parent, new THREE.LatheGeometry(profile, 48), china, position);
  const [x, y, z] = position;
  kit.add(parent, new THREE.CircleGeometry(0.0375, 40), new THREE.MeshStandardMaterial({ color: "#1a0d05", roughness: 0.15 }), [x, y + 0.082, z], [-Math.PI / 2, 0, 0]);
  kit.add(parent, new THREE.TorusGeometry(0.027, 0.0065, 14, 36, Math.PI * 1.15), china, [x + 0.04, y + 0.05, z], [0, 0, -Math.PI * 0.575]);
}

export async function buildSwitchboard(scene, base, small, { tools, lines, title, address }) {
  const kit = createKit(scene, base, small);
  const { add, box, glow, jobs, surface } = kit;
  const wood = surface("parquet", 0.5, 0.5, true);
  wood.color.set("#8a5a35");
  const enamel = new THREE.MeshPhysicalMaterial({ color: "#13231b", roughness: 0.42, clearcoat: 0.6, clearcoatRoughness: 0.3 });
  const rubber = new THREE.MeshStandardMaterial({ color: "#0c0c0b", roughness: 0.7 });

  // The room: a brick wall and the floor, enough to be somewhere.
  const brick = surface("brick", 4.4, 2.2);
  brick.color.set("#8d7f74");
  add(scene, new THREE.PlaneGeometry(7, 3.5), brick, [0, 1.75, -0.86]);
  const floor = surface("parquet", 3.5, 2.5, true);
  floor.color.set("#7c6754");
  add(scene, new THREE.PlaneGeometry(7, 5), floor, [0, 0, 1.6], [-Math.PI / 2, 0, 0]);
  jobs.push(kit.model("metal-office-desk", scene, DESK, [0, 0, 0]));

  // The cabinet.
  const board = new THREE.Group();
  board.position.set(0, DESK, -0.06);
  scene.add(board);
  const W = 1.26, H = 0.64;
  box(board, [W, 0.05, 0.27], [0, H + 0.005, -0.115], wood, 0.012);
  box(board, [W, 0.05, 0.27], [0, 0.025, -0.115], wood, 0.012);
  for (const x of [-1, 1]) box(board, [0.045, H, 0.27], [x * (W / 2 - 0.022), H / 2, -0.115], wood, 0.012);
  box(board, [W - 0.08, H - 0.03, 0.02], [0, H / 2, -0.02], enamel);
  for (const x of [-1, 1]) for (const y of [0.075, H - 0.055]) add(board, new THREE.SphereGeometry(0.009, 16, 10), brass, [x * (W / 2 - 0.065), y, -0.012]);
  // The shelf where the cords rest.
  const shelf = new THREE.Group();
  shelf.position.set(0, 0.012, 0.12);
  shelf.rotation.x = 0.1;
  board.add(shelf);
  box(shelf, [W, 0.05, 0.27], [0, 0.018, 0.015], wood, 0.012);
  box(shelf, [W - 0.07, 0.006, 0.21], [0, 0.045, 0.02], enamel);

  const label = (parent, texture, w, position, turn = [0, 0, 0]) => {
    const mesh = add(parent, new THREE.PlaneGeometry(w, w * 0.275), new THREE.MeshStandardMaterial({ map: texture, roughness: 0.75 }), position, turn);
    mesh.castShadow = false;
    return mesh;
  };
  const sign = canvasTexture(1400, 176, (g, w, h) => {
    const back = g.createLinearGradient(0, 0, 0, h);
    back.addColorStop(0, "#d9b36c");
    back.addColorStop(1, "#a97d3a");
    g.fillStyle = back;
    g.fillRect(0, 0, w, h);
    write(g, title, 46, 122, 108, 700, "#22170a");
    g.textAlign = "right";
    write(g, address, w - 46, 116, 66, 600, "#3a2810");
  });
  const name = add(board, new THREE.PlaneGeometry(0.62, 0.078), new THREE.MeshStandardMaterial({ map: sign, roughness: 0.38, metalness: 0.55 }), [0.2, 0.548, -0.008]);
  name.castShadow = false;

  const lamp = (position, radius = 0.0105) => {
    add(board, new THREE.TorusGeometry(radius + 0.003, 0.0032, 12, 28), brass, position);
    const jewel = add(board, new THREE.SphereGeometry(radius, 20, 14), new THREE.MeshBasicMaterial({ color: OFF.clone() }), position);
    jewel.castShadow = false;
    return jewel.material.color;
  };

  // Sockets: two rows of three.
  const pick = [];
  const sockets = lines.map((line, i) => {
    const x = -0.09 + (i % 3) * 0.265;
    const y = i < 3 ? 0.42 : 0.225;
    add(board, new THREE.CylinderGeometry(0.021, 0.021, 0.012, 6), brass, [x, y, -0.004], [Math.PI / 2, 0, 0]);
    add(board, new THREE.TorusGeometry(0.0145, 0.004, 14, 32), brass, [x, y, 0.004]);
    add(board, new THREE.CircleGeometry(0.0125, 24), rubber, [x, y, 0.005]).castShadow = false;
    label(board, plate(line.name, line.provider), 0.2, [x, y - 0.066, -0.007]);
    const touch = new THREE.Mesh(new THREE.BoxGeometry(0.24, 0.17, 0.05), new THREE.MeshBasicMaterial({ visible: false }));
    touch.position.set(x, y - 0.025, 0.02);
    touch.userData.pick = { kind: "line", index: i };
    board.add(touch);
    pick.push(touch);
    return { at: new THREE.Vector3(x, y, 0.004), light: lamp([x, y + 0.045, -0.006]) };
  });

  // Keys in their locks, on the left.
  const locks = [0, 1, 2, 3].map((i) => {
    const x = -0.505 + (i % 2) * 0.135;
    const y = i < 2 ? 0.42 : 0.225;
    add(board, new THREE.CylinderGeometry(0.029, 0.031, 0.014, 40), brass, [x, y, -0.004], [Math.PI / 2, 0, 0]);
    add(board, new THREE.BoxGeometry(0.005, 0.024, 0.002), rubber, [x, y, 0.004]).castShadow = false;
    label(board, plate(`Key ${i + 1}`, "one of yours"), 0.108, [x, y - 0.058, -0.007]);
    const key = new THREE.Group();
    const blade = new THREE.Group();
    key.add(blade);
    add(blade, new THREE.CylinderGeometry(0.0045, 0.0045, 0.058, 14), brass, [0, 0, 0.012], [Math.PI / 2, 0, 0]);
    add(blade, new THREE.CylinderGeometry(0.0072, 0.0072, 0.006, 18), brass, [0, 0, 0.024], [Math.PI / 2, 0, 0]);
    add(blade, new THREE.TorusGeometry(0.0165, 0.0048, 14, 36), brass, [0, 0, 0.06], [0, Math.PI / 2, 0]);
    add(blade, new THREE.BoxGeometry(0.004, 0.015, 0.011), brass, [0, -0.008, -0.012]);
    board.add(key);
    const touch = new THREE.Mesh(new THREE.BoxGeometry(0.12, 0.16, 0.1), new THREE.MeshBasicMaterial({ visible: false }));
    touch.position.set(x, y - 0.02, 0.04);
    touch.userData.pick = { kind: "key", index: i };
    board.add(touch);
    pick.push(touch);
    return { key, blade, home: new THREE.Vector3(x, y, 0.004), out: 0, want: 0, spin: 0, light: lamp([x, y + 0.045, -0.006]) };
  });
  // A key taken out lies on the shelf, in front of its lock.
  const RESTS = locks.map((_, i) => new THREE.Vector3(-0.55 + i * 0.075, 0.075, 0.13 + (i % 2) * 0.05));

  // Cords: where each one comes out of the shelf, its colour, its plug.
  const CLOTH = [["#cfc4ae", "#8f836c"], ["#2f8f5b", "#1c5c3a"], ["#c8703c", "#81421f"]];
  const cords = tools.map((tool, i) => {
    const x = -0.12 + i * 0.27;
    const foot = new THREE.Vector3(x, 0.06, 0.16);
    add(board, new THREE.CylinderGeometry(0.019, 0.022, 0.014, 32), brass, [x, 0.058, 0.16], [0.1, 0, 0]);
    label(shelf, plate(tool, "coding tool"), 0.15, [x, 0.0495, 0.095], [-Math.PI / 2, 0, 0]);
    const cord = new THREE.Mesh(new THREE.BufferGeometry(), cloth(...CLOTH[i]));
    cord.castShadow = cord.receiveShadow = true;
    board.add(cord);
    const plug = new THREE.Group();
    add(plug, new THREE.CylinderGeometry(0.0125, 0.0105, 0.052, 24), cord.material, [0, 0, 0.034], [Math.PI / 2, 0, 0]);
    add(plug, new THREE.CylinderGeometry(0.0135, 0.0135, 0.009, 24), brass, [0, 0, 0.007], [Math.PI / 2, 0, 0]);
    add(plug, new THREE.CylinderGeometry(0.0055, 0.0055, 0.03, 16), brass, [0, 0, -0.012], [Math.PI / 2, 0, 0]);
    board.add(plug);
    const spark = new THREE.Mesh(new THREE.SphereGeometry(0.0098, 16, 12), new THREE.MeshBasicMaterial({ color: LIVE.clone().multiplyScalar(0.6) }));
    board.add(spark);
    return { foot, cord, plug, spark, tip: new THREE.Vector3(), from: new THREE.Vector3(), to: new THREE.Vector3(), way: 1, line: -1, slot: 0, curve: null };
  });
  const shape = (c) => {
    const lift = 0.1 + c.tip.distanceTo(c.foot) * 0.22;
    const tail = c.tip.clone().add(new THREE.Vector3(0, 0, 0.055));
    c.curve = new THREE.CubicBezierCurve3(c.foot, c.foot.clone().add(new THREE.Vector3(0, lift * 0.75, lift * 0.5)), tail.clone().add(new THREE.Vector3(0, -lift * 0.35, lift * 1.05)), tail);
    c.cord.geometry.dispose();
    c.cord.geometry = new THREE.TubeGeometry(c.curve, 56, 0.0082, 12);
    c.plug.position.copy(c.tip);
  };

  mug(kit, scene, [-0.69, DESK, 0.24]);
  jobs.push(kit.model("desk-lamp-arm-01", scene, 0.9, [-0.78, DESK, 0.1], 2.75).then((holder) =>
    kit.lit(holder, { color: "#ffbd72", power: 2.4, target: [-0.22, DESK + 0.26, -0.02], haze: 0.1, angle: 0.8 })));
  // The lamp gives the mood; a second one out of the picture lets every plate be read.
  const above = new THREE.SpotLight("#ffdcb0", 4.2, 5, 0.42, 0.9, 1.8);
  above.position.set(0.75, 2.5, 1.5);
  above.target.position.set(0.04, DESK + 0.26, 0);
  above.castShadow = true;
  above.shadow.mapSize.set(small ? 1024 : 2048, small ? 1024 : 2048);
  above.shadow.bias = -0.0004;
  above.shadow.normalBias = 0.01;
  scene.add(above, above.target);
  glow(scene, "#ff9c4a", 0.8, [1.5, 1.9, -0.4], 2.6);
  glow(scene, "#ff9c4a", 0.5, [-1.5, 1.6, -0.4], 2.4);
  scene.add(new THREE.HemisphereLight("#6d7a92", "#2a1d12", 0.4));

  await Promise.all(jobs);

  const state = { plugged: [], out: [], active: -1 };
  let first = true;
  /** `plugged[tool] = line`, `out` = the locks without a key, `chosen` = the tool the page is moving. */
  const set = ({ plugged, out }) => {
    state.out = out;
    state.active = [0, 1, 2, 3].find((i) => !out.includes(i)) ?? -1;
    locks.forEach((lock, i) => { lock.want = out.includes(i) ? 1 : 0; if (first) lock.out = lock.want; });
    // Two cords on one line stand side by side.
    const seats = new Map();
    plugged.forEach((line, i) => {
      const c = cords[i];
      const seat = seats.get(line) ?? 0;
      seats.set(line, seat + 1);
      const to = sockets[line].at.clone().add(new THREE.Vector3(seat * 0.027, -seat * 0.004, 0));
      if (c.to.equals(to)) return;
      c.from.copy(first ? to : c.tip);
      c.to.copy(to);
      c.line = line;
      c.way = first ? 1 : 0;
      if (first) c.tip.copy(to);
    });
    if (first) cords.forEach(shape);
    first = false;
  };

  const soft = (k) => k * k * (3 - 2 * k);
  const middle = new THREE.Vector3();
  /** Returns true while something throws a moving shadow. */
  const tick = (time, dt, still) => {
    let moving = false;
    const speaking = state.active >= 0;
    for (const c of cords) {
      if (c.way < 1) {
        c.way = still ? 1 : Math.min(1, c.way + dt / 0.95);
        const k = soft(c.way);
        c.tip.lerpVectors(c.from, c.to, k);
        c.tip.z += Math.sin(Math.PI * k) * 0.13;
        shape(c);
        moving = true;
      }
      const run = (time * 0.42 + cords.indexOf(c) * 0.37) % 1;
      c.spark.visible = speaking && c.way === 1 && !still;
      if (c.spark.visible) c.spark.position.copy(c.curve.getPoint(run));
    }
    sockets.forEach((socket, i) => {
      const busy = cords.some((c) => c.line === i && c.way === 1);
      socket.light.lerp(busy ? (speaking ? LIVE : LOST) : OFF, still ? 1 : 1 - Math.exp(-dt * 9));
    });
    locks.forEach((lock, i) => {
      const step = still ? 1 : dt / 0.8;
      if (lock.out !== lock.want) {
        lock.out = lock.want > lock.out ? Math.min(1, lock.out + step) : Math.max(0, lock.out - step);
        moving = true;
      }
      const spin = i === state.active ? Math.PI / 2 : 0;
      if (Math.abs(spin - lock.spin) > 0.002) {
        lock.spin += (spin - lock.spin) * (still ? 1 : 1 - Math.exp(-dt * 8));
        moving = true;
      }
      const k = soft(lock.out);
      middle.copy(lock.home).lerp(RESTS[i], soft(Math.max(0, (k - 0.25) / 0.75)));
      middle.z += Math.sin(Math.PI * Math.min(1, k * 1.05)) * 0.1;
      lock.key.position.copy(middle);
      lock.key.rotation.set(k * 0.1, k * (0.5 + i * 0.25), lock.spin * (1 - k) + k * Math.PI / 2);
      lock.light.lerp(i === state.active ? LIVE : OFF, still ? 1 : 1 - Math.exp(-dt * 9));
    });
    return moving;
  };
  return { set, tick, pick };
}
