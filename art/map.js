// The map of the Channel, turned so that the paper goes from left to right.
// One unit is 1 km. x goes along the paper, y up, and z to the viewer. The coast comes from Natural Earth.
import * as T from "three";
import { printer, ship } from "./landmarks.js";
import { CORAL, INK, add, box, cylinder, light, material, paint, sphere } from "./shapes.js";

const coast = await (await fetch("coast.json")).json();
const END = 74.1;
const FINISH = 42.2;
const GROUND = 1.7;
const PLUM = 0x4a2d63;
const LIME = 0xc9ee3f;
const WHITE = 0xffffff;
// The posts of the finish: the first is in front of the paper, the second behind it.
const POSTS = [
  [FINISH - 6, 3.4],
  [FINISH + 6, -3.4],
];
const TAPE = 5.1;
const TOWNS = [
  [-1.6, 3.6, 7],
  [-9.5, -5.2, 4],
  [35.4, -21, 9],
  [50.6, 5.2, 8],
  [66, -35, 6],
  [80, 8.6, 5],
  [-24, 11, 7],
  [57, -14, 4],
];

let seed = 7;

function random() {
  seed = (seed * 16807) % 2147483647;

  return seed / 2147483647;
}

function isLand(x, z) {
  return coast.some((line) => {
    let inside = false;

    line.forEach(([ax, ay], i) => {
      const [bx, by] = line[(i + 1) % line.length];

      if (ay > -z !== by > -z && x < ((bx - ax) * (-z - ay)) / (by - ay) + ax) {
        inside = !inside;
      }
    });

    return inside;
  });
}

function isFree(x, z, space) {
  const corners = [
    [space, 0],
    [-space, 0],
    [0, space],
    [0, -space],
  ];

  return (
    corners.every(([dx, dz]) => isLand(x + dx, z + dz)) &&
    (x < -9 - space || x > END + 6 || Math.abs(z) > 3.6 + space) &&
    TOWNS.every(([tx, tz]) => Math.hypot(x - tx, z - tz) > 3.2 + space)
  );
}

/** One layer of the land, `wider` than the coast. */
function layer(group, mat, from, height, wider, round = 0.05) {
  for (const line of coast) {
    const curve = new T.CatmullRomCurve3(
      line.map(([x, y]) => new T.Vector3(x, y, 0)),
      true,
      "centripetal",
    );
    const shape = new T.Shape(curve.getPoints(line.length * 4).map(({ x, y }) => new T.Vector2(x, y)));
    const geometry = new T.ExtrudeGeometry(shape, {
      depth: height - round,
      bevelEnabled: true,
      bevelSize: wider,
      bevelThickness: round,
      bevelSegments: 5,
    });
    add(group, geometry, mat, [0, from, 0], [-Math.PI / 2, 0, 0]);
  }
}

/** The paper of an old printer, with a green bar on each second group of rows. */
function paperTexture() {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 512;
  const pen = canvas.getContext("2d");
  pen.fillStyle = "#fffdf4";
  pen.fillRect(0, 0, 512, 512);
  pen.fillStyle = "#cfeeb4";
  pen.fillRect(0, 0, 256, 512);
  pen.fillStyle = "#6a5a78";

  for (let row = 0; row < 8; row++) {
    const columns = [
      [70, 70],
      [170, 110],
      [310, 60 + ((row * 37) % 50)],
    ];

    for (const [start, length] of columns) {
      pen.fillRect(row * 64 + 22, start, 20, length);
    }

    for (const edge of [26, 486]) {
      pen.beginPath();
      pen.arc(row * 64 + 32, edge, 9, 0, 7);
      pen.fill();
    }
  }

  const texture = new T.CanvasTexture(canvas);
  texture.colorSpace = T.SRGBColorSpace;
  texture.wrapS = T.RepeatWrapping;
  texture.repeat.set(END / 3, 1);
  texture.anisotropy = 16;

  return texture;
}

function post(group, [x, z]) {
  add(group, cylinder(0.42, 0.42, 7.6), paint(PLUM), [x, GROUND + 3.8, z]);
  add(group, cylinder(0.95, 1.1, 0.5), paint(INK), [x, GROUND + 0.25, z]);
  add(group, sphere(0.72), light(LIME), [x, GROUND + 8.1, z]);
}

function town(group, [x, z, houses]) {
  for (let i = 0; i < houses; i++) {
    const angle = i * 2.4;
    const away = 0.85 * Math.sqrt(i);
    const place = [x + Math.cos(angle) * away * 1.25, z + Math.sin(angle) * away];

    if (isLand(...place)) {
      const height = 0.7 + random() * 0.6;
      add(group, box(0.9, height, 0.8, 0.08), paint(0xfff6e6), [place[0], GROUND + height / 2, place[1]]);
      const roof = new T.ConeGeometry(0.78, 0.6, 4);
      add(group, roof, paint(CORAL), [place[0], GROUND + height + 0.28, place[1]], [0, Math.PI / 4, 0]);
    }
  }
}

function lighthouse(group, x, z) {
  for (let i = 0; i < 5; i++) {
    const width = 0.62 - i * 0.06;
    add(group, cylinder(width - 0.06, width, 0.8), paint(i % 2 ? CORAL : WHITE), [x, GROUND + 0.4 + i * 0.8, z]);
  }

  add(group, cylinder(0.5, 0.5, 0.14), paint(INK), [x, GROUND + 4.05, z]);
  add(group, sphere(0.34), light(0xffe27a), [x, GROUND + 4.4, z]);
  add(group, new T.ConeGeometry(0.46, 0.5, 32), paint(CORAL), [x, GROUND + 4.9, z]);
}

export function map() {
  const group = new T.Group();
  const sea = new T.MeshStandardMaterial({ color: 0x1f6fd0, roughness: 0.75 });
  add(group, new T.PlaneGeometry(260, 160), sea, [30, 0, 0], [-Math.PI / 2, 0, 0]);
  layer(group, paint(0x3488e0, { clearcoat: 0 }), -0.1, 0.13, 2.6);
  layer(group, paint(0x62b6f0, { clearcoat: 0 }), 0, 0.09, 1.3);
  layer(group, paint(0xffe9bd, { clearcoat: 0 }), 0, 0.3, 0.55);
  layer(group, paint(0xfffaf0, { clearcoat: 0 }), 0.2, 1.25, 0.05);
  layer(group, paint(0x24845f, { clearcoat: 0, roughness: 0.8 }), 1.4, GROUND - 1.4, 0.12, 0.15);

  const greens = [0x2a8f67, 0x1f7a59, 0x359a6c, 0x23836a].map((color) =>
    paint(color, { clearcoat: 0, roughness: 0.9 }),
  );
  const wood = [0x14644c, 0x0f5847, 0x1b7352].map((color) => paint(color, { clearcoat: 0, roughness: 0.8 }));

  for (let x = -45; x < 115; x += 4.6) {
    for (let z = -46; z < 30; z += 4.2) {
      const [px, pz] = [x + random() * 1.6, z + random() * 1.6];
      const [width, depth, kind] = [2.6 + random() * 1.5, 2.2 + random() * 1.5, random()];

      if (kind < 0.62 && isLand(px - 3, pz) && isLand(px + 3, pz) && isLand(px, pz - 3) && isLand(px, pz + 3)) {
        const mat = greens[Math.floor(random() * 4)];
        add(group, box(width, 0.1, depth, 0.05), mat, [px, GROUND, pz], [0, 0.16 - random() * 0.3, 0]);
      }

      if (kind > 0.5 && isFree(px, pz, 1.6)) {
        for (let i = 0; i < 3 + kind * 5; i++) {
          const size = 0.42 + random() * 0.34;
          const place = [px + random() * 3 - 1.5, GROUND + size * 1.1, pz + random() * 2.4 - 1.2];
          add(group, new T.ConeGeometry(size, size * 2.6, 24), wood[i % 3], place);
        }
      }
    }
  }

  TOWNS.forEach((place) => town(group, place));
  lighthouse(group, 35, -3.1);

  const sheet = new T.MeshStandardMaterial({ map: paperTexture(), roughness: 0.85 });
  const edge = paint(0xe6dcc0, { clearcoat: 0 });
  const top = GROUND + 0.75;
  add(group, new T.BoxGeometry(END, 0.16, 4.3), [edge, edge, sheet, edge, edge, edge], [END / 2, top, 0]);

  const machine = printer();
  machine.scale.setScalar(2.25);
  machine.position.set(-4, GROUND, 0);
  group.add(machine);
  POSTS.forEach((place) => post(group, place));

  add(group, cylinder(0.24, 0.24, 9.6), paint(INK), [END + 0.7, GROUND + 4.8, 0]);
  add(group, cylinder(1, 1.15, 0.5), paint(PLUM), [END + 0.7, GROUND + 0.25, 0]);
  add(group, sphere(0.45), light(LIME), [END + 0.7, GROUND + 9.8, 0]);

  return group;
}

/** The post in front of the firefly. The map has it too, with its shadow. */
export function frontPost() {
  const group = new T.Group();
  post(group, POSTS[0]);

  return group;
}

/** The cloth of the flag. `part` goes from 0 to 1 in one wave. */
export function cloth({ part }) {
  const group = new T.Group();
  const [width, height] = [6.6, 3.9];
  const geometry = new T.PlaneGeometry(width, height, 80, 24);
  const points = geometry.attributes.position;

  for (let i = 0; i < points.count; i++) {
    const out = points.getX(i) / width + 0.5; // 0 at the pole, 1 at the free end
    const wave = out * 7.5 - part * Math.PI * 2;
    const y = points.getY(i) + Math.sin(wave - 0.6) * 0.34 * out - out * out * 0.35;
    points.setXYZ(i, points.getX(i) - out * 0.3, y, Math.sin(wave) * 0.85 * out ** 0.7);
  }

  geometry.computeVertexNormals();
  const canvas = document.createElement("canvas");
  canvas.width = 676;
  canvas.height = 400;
  const pen = canvas.getContext("2d");
  pen.fillStyle = "#ff5a3c";
  pen.fillRect(0, 0, 676, 400);
  pen.fillStyle = "#e6ff7a";
  pen.translate(338, 200);
  pen.fill(new Path2D("M44 -170 L-88 20 H-13 L-47 170 L88 -26 H10 Z"));
  const texture = new T.CanvasTexture(canvas);
  texture.colorSpace = T.SRGBColorSpace;
  texture.anisotropy = 16;
  const mat = material(WHITE, { map: texture, side: T.DoubleSide, roughness: 0.6, clearcoat: 0.2 });
  add(group, geometry, mat, [END + 0.9 + width / 2, GROUND + 7.4, 0]);

  return group;
}

const LINKS = 22;

/** One half of the ribbon: from a post to the middle, a while after the firefly has torn it. */
function half(from, to, time) {
  const length = from.distanceTo(to) / LINKS;
  const points = Array.from({ length: LINKS + 1 }, (_, i) => from.clone().lerp(to, i / LINKS));
  const before = points.map((point, i) =>
    point.clone().sub(new T.Vector3(0.42, 0.06, 0.2).multiplyScalar((i / LINKS) ** 3)),
  );

  for (let step = 0; step < time; step++) {
    for (let i = 1; i <= LINKS; i++) {
      const speed = points[i].clone().sub(before[i]).multiplyScalar(0.975);
      before[i].copy(points[i]);
      points[i].add(speed).add(new T.Vector3(0, -0.011, 0));
    }

    for (let pass = 0; pass < 30; pass++) {
      for (let i = 1; i <= LINKS; i++) {
        const way = points[i].clone().sub(points[i - 1]);
        way.multiplyScalar(1 - length / way.length());

        if (i === 1) {
          points[i].sub(way);
        } else {
          points[i].addScaledVector(way, -0.5);
          points[i - 1].addScaledVector(way, 0.5);
        }
      }
    }
  }

  return points;
}

function tapeTexture() {
  const canvas = document.createElement("canvas");
  canvas.width = 2048;
  canvas.height = 420;
  const pen = canvas.getContext("2d");
  pen.fillStyle = "#ffffff";
  pen.fillRect(0, 0, 2048, 420);
  pen.fillStyle = "#ff5a3c";
  pen.fillRect(0, 0, 2048, 30);
  pen.fillRect(0, 390, 2048, 30);
  pen.fillStyle = "#1f1429";
  pen.font = "800 330px Bricolage";
  pen.textAlign = "center";
  pen.letterSpacing = "40px";
  pen.fillText("FINISH", 1044, 326);
  const texture = new T.CanvasTexture(canvas);
  texture.colorSpace = T.SRGBColorSpace;
  texture.anisotropy = 16;

  return texture;
}

/** The ribbon of the finish. At time 0 it is whole. */
export function tape({ time }) {
  const group = new T.Group();
  const [a, b] = POSTS.map(([x, z]) => new T.Vector3(x, GROUND + TAPE, z));
  const middle = a.clone().lerp(b, 0.5);
  const mat = new T.MeshStandardMaterial({ map: tapeTexture(), side: T.DoubleSide, roughness: 0.7 });

  [
    [a, 0, 0.5],
    [b, 1, 0.5],
  ].forEach(([from, start, end]) => {
    const points = half(from, middle, time);
    const place = [];
    const uv = [];
    const index = [];

    points.forEach((point, i) => {
      const next = points[Math.min(LINKS, i + 1)];
      const way = next
        .clone()
        .sub(points[Math.max(0, i - 1)])
        .normalize();
      // The ribbon stays upright at the post, and turns with its fall.
      const side = new T.Vector3(-way.y * Math.sign(middle.x - from.x), Math.hypot(way.x, way.z), 0);
      side.normalize().multiplyScalar(1.4);

      for (const sign of [1, -1]) {
        place.push(point.x + side.x * sign, point.y + side.y * sign, point.z);
        uv.push(start + ((end - start) * i) / LINKS, sign / 2 + 0.5);
      }

      if (i < LINKS) {
        index.push(i * 2, i * 2 + 1, i * 2 + 2, i * 2 + 1, i * 2 + 3, i * 2 + 2);
      }
    });

    const geometry = new T.BufferGeometry();
    geometry.setAttribute("position", new T.Float32BufferAttribute(place, 3));
    geometry.setAttribute("uv", new T.Float32BufferAttribute(uv, 2));
    geometry.setIndex(index);
    geometry.computeVertexNormals();
    add(group, geometry, mat);
  });

  return group;
}

/** The ferry, on its way to France or back. */
export function ferry({ back }) {
  const group = new T.Group();
  const boat = ship();
  boat.scale.setScalar(1.75);
  boat.rotation.y = back ? Math.PI + 0.2 : -0.2;
  boat.position.y = -0.4;
  group.add(boat);

  return group;
}
