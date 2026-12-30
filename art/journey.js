// The walk along the paper, from the side: England, the sea, and France.
// One unit is 1 rem on the homepage. x goes along the paper, y up from it, and z to the viewer.
import * as T from "three";
import { ship } from "./landmarks.js";
import { CORAL, INK, add, ball, box, cylinder, light, material, paint, sphere, tube } from "./shapes.js";

export const TILE = 64; // The land repeats after this width.
const PLUM = 0x4a2d63;
const LIME = 0xc9ee3f;
const WHITE = 0xffffff;
const GRASS = [0x3f9f68, 0x2f8a5c, 0x57b077];
const POSTS = [
  [-3.4, 1.7],
  [3.4, -1.7],
];

let seed; // Each picture with random parts sets its own.

function random() {
  seed = (seed * 16807) % 2147483647;

  return seed / 2147483647;
}

const matte = (color) => paint(color, { clearcoat: 0, roughness: 0.85 });
const wave = (x, turns, start = 0) => Math.cos((x / TILE) * Math.PI * 2 * turns + start);
const backHill = (x) => 6.4 + 1.5 * wave(x, 1) + 0.7 * wave(x, 3);
const frontHill = (x) => 3.4 - 0.9 * wave(x, 2) + 0.5 * wave(x, 5);

/** A slice of land from `left` to `right`, with its top at `top(x)`. */
function slice(group, mat, [left, right], top, [near, depth], base = () => -3) {
  const shape = new T.Shape();
  const steps = Math.round((right - left) * 3);
  shape.moveTo(left, base(left));

  for (let i = 0; i <= steps; i++) {
    const x = left + ((right - left) * i) / steps;
    shape.lineTo(x, top(x));
  }

  for (let i = steps; i > 0; i--) {
    const x = left + ((right - left) * i) / steps;
    shape.lineTo(x, base(x));
  }

  add(group, new T.ExtrudeGeometry(shape, { depth, bevelEnabled: false }), mat, [0, 0, near - depth]);
}

function tree(group, x, y, z, size) {
  add(group, cylinder(0.1 * size, 0.15 * size, 1 * size), matte(0x7d4b2d), [x, y + 0.4 * size, z]);

  if (random() < 0.5) {
    add(group, new T.ConeGeometry(0.75 * size, 2.3 * size, 32), matte(0x1d7a58), [x, y + 1.9 * size, z]);
  } else {
    add(group, sphere(0.85 * size), matte(0x2a8f5a), [x, y + 1.5 * size, z]);
    add(group, sphere(0.55 * size), matte(0x2a8f5a), [x + 0.6 * size, y + 1.2 * size, z + 0.2]);
  }
}

function house(group, x, y, z, size = 1) {
  add(group, box(1.5 * size, 1.3 * size, 1.2 * size, 0.06), matte(0xfff1dc), [x, y + 0.55 * size, z]);
  const roof = new T.ConeGeometry(1.25 * size, 0.95 * size, 4);
  add(group, roof, paint(CORAL), [x, y + 1.65 * size, z], [0, Math.PI / 4, 0]);

  for (const side of [-0.36, 0.36]) {
    add(group, box(0.32 * size, 0.4 * size, 0.06, 0.02), light(0xffd66b), [
      x + side * size,
      y + 0.6 * size,
      z + 0.61 * size,
    ]);
  }
}

/** The white cliffs of Dover. The sea starts at x = 4. */
export function england() {
  seed = 11;
  const group = new T.Group();
  const top = (x) => 7.6 + 1.1 * wave(x, 1, 0.6) + 0.5 * wave(x, 4) - (x > 1 ? (x - 1) ** 2 * 0.12 : 0);
  const chalk = matte(0xfffaf0);

  for (let x = -70; x < 4; x += 1.7) {
    // The front of the cliff is not flat.
    const near = -2.4 + random() * 0.9;
    slice(group, chalk, [x, Math.min(4 - random() * 0.4, x + 1.75)], (at) => top(at) - 0.5, [near, 8]);
  }

  slice(group, matte(GRASS[0]), [-70, 3.9], top, [-1.3, 9], (x) => top(x) - 0.75 - 0.25 * Math.sin(x * 2.1));

  for (const [x, size] of [
    [-40, 1],
    [-37.6, 0.85],
    [-24, 1],
    [-21.4, 1.1],
    [-16.6, 0.9],
  ]) {
    house(group, x, top(x) - 0.1, -4, size);
  }

  for (const x of [-46, -44, -33, -31.2, -28, -12.8, -11]) {
    tree(group, x, top(x) - 0.1, -4 - random() * 2, 0.9 + random() * 0.5);
  }

  return group;
}

/** The beach of France, up to the first hill of the land. The sea ends at x = 0. */
export function shore() {
  const group = new T.Group();
  // Each layer comes out of the water, and meets the land at x = 16.
  const rise = (x, from, to) => -3 + (to + 3) * T.MathUtils.smoothstep(x, from, 16);
  slice(group, matte(0xf6dca6), [-2, 11], (x) => -3 + 3.9 * Math.sin(((x + 2) / 13) * Math.PI) ** 0.8, [-0.6, 9]);
  slice(group, matte(GRASS[1]), [1, 16], (x) => rise(x, -3, backHill(0)), [-4.5, 5]);
  slice(group, matte(GRASS[0]), [2, 16], (x) => rise(x, 0, frontHill(0)), [-0.5, 4]);
  slice(group, matte(GRASS[2]), [5, 16], (x) => rise(x, 4, frontHill(21) * 0.45 - 0.2), [-0.1, 0.5]);

  for (let i = 0; i < 5; i++) {
    const width = 0.95 - i * 0.09;
    add(group, cylinder(width - 0.09, width, 1.35), paint(i % 2 ? CORAL : WHITE), [8.4, 3 + i * 1.35, -6]);
  }

  add(group, cylinder(0.8, 0.8, 0.22), paint(INK), [8.4, 9.2, -6]);
  add(group, sphere(0.55), light(0xffe27a), [8.4, 9.8, -6]);
  add(group, new T.ConeGeometry(0.75, 0.8, 32), paint(CORAL), [8.4, 10.6, -6]);

  return group;
}

/** The hills of France. They repeat, so everything near an end is there twice. */
export function land() {
  seed = 11;
  const group = new T.Group();
  const all = [-8, TILE + 8];
  slice(group, matte(GRASS[1]), all, backHill, [-4.5, 5]);
  slice(group, matte(GRASS[0]), all, frontHill, [-0.5, 4]);
  slice(group, matte(GRASS[2]), all, (x) => frontHill(x + 21) * 0.45 - 0.2, [-0.1, 0.5]);

  const things = [
    ...[5, 7, 15, 30, 33, 35, 47, 50, 61].map((x) => ["tree", x, backHill, -6]),
    ...[2, 11, 13, 26, 40, 42, 55].map((x) => ["tree", x, frontHill, -2]),
    ...[20, 22.6, 24.8, 57].map((x) => ["house", x, backHill, -6]),
    ...[36, 38.4].map((x) => ["house", x, frontHill, -2.4]),
  ];

  for (const [kind, x, hill, z] of things) {
    const size = 0.85 + random() * 0.45;
    const before = seed;

    for (const at of [x, x - TILE, x + TILE]) {
      seed = before;
      (kind === "tree" ? tree : house)(group, at, hill(x) - 0.15, z, size);
    }
  }

  return group;
}

/** Someone who walks to the right. `step` goes from 0 to 1 in two steps; without it, they stand. */
export function walker({ step }) {
  const group = new T.Group();
  const person = new T.Group();
  person.rotation.y = 1.02;
  group.add(person);
  const swing = step === undefined ? 0 : Math.sin(step * Math.PI * 2);
  const jacket = paint(0xffb62e);
  const trousers = paint(0x2f4fa8);
  const skin = material(0xc98458, { roughness: 0.6, clearcoat: 0.2 });
  const lift = step === undefined ? 0 : Math.abs(Math.cos(step * Math.PI * 2)) * 0.22;
  const body = new T.Group();
  body.position.y = lift;
  person.add(body);

  for (const side of [-1, 1]) {
    const angle = side * swing * 0.62;
    const forward = side * Math.cos((step ?? 0.25) * Math.PI * 2) > 0; // This leg is in the air.
    const bend = step === undefined ? 0 : forward ? 0.85 * Math.abs(Math.cos(step * Math.PI * 2)) : 0.08;
    const hip = [side * 0.42, 3.1, 0];
    const knee = [hip[0], hip[1] - 1.4 * Math.cos(angle + bend * 0.4), 1.4 * Math.sin(angle + bend * 0.4)];
    const low = angle - bend * 0.6;
    const foot = [hip[0], knee[1] - 1.35 * Math.cos(low), knee[2] + 1.35 * Math.sin(low)];
    tube(body, [hip, knee, foot], 0.4, trousers, 0.85);
    ball(body, 0.42, paint(INK), [foot[0], foot[1] - 0.05, foot[2] + 0.18], [0.95, 0.7, 1.45]);

    const arm = -angle * 0.95;
    const shoulder = [side * 0.92, 5.05, 0];
    const elbow = [side * 1.16, 4.15, 0.9 * Math.sin(arm)];
    const hand = [side * 1.12, 3.5, 0.9 * Math.sin(arm) + 0.75 * Math.sin(arm + 0.5) + 0.1];
    tube(body, [shoulder, elbow, hand], 0.3, jacket, 0.9);
    ball(body, 0.31, skin, hand);
  }

  ball(body, 1, jacket, [0, 4.35, 0], [0.98, 1.32, 0.78]);
  add(body, box(1.5, 1.9, 0.85, 0.35), paint(0x18a587), [0, 4.6, -1.02]);
  add(body, box(1.05, 0.75, 0.4, 0.18), paint(0x0f7f68), [0, 4.2, -1.5]);
  add(body, cylinder(0.28, 0.28, 1.75), paint(CORAL), [0, 5.75, -1.05], [0, 0, Math.PI / 2]);

  const head = new T.Group();
  head.position.set(0, 6.75, 0.05);
  body.add(head);
  ball(head, 1.08, skin, [0, 0, 0], [1, 0.98, 0.98]);
  ball(head, 1.13, matte(0x3a2430), [0, 0.12, -0.14], [1.01, 0.98, 0.98]);
  const cap = new T.SphereGeometry(1.2, 64, 32, 0, Math.PI * 2, 0, Math.PI * 0.42);
  add(head, cap, paint(CORAL), [0, 0.18, 0]);
  add(head, cylinder(0.92, 0.92, 0.14), paint(CORAL), [0, 0.52, 0.75], [0.12, 0, 0]);

  for (const side of [-1, 1]) {
    ball(head, 0.15, material(0x140c1b, { roughness: 0.1 }), [side * 0.36, 0.02, 0.98], [0.9, 1.25, 0.6]);
    ball(head, 0.17, matte(0xe07a5c), [side * 0.62, -0.3, 0.82], [1, 0.65, 0.5]);
  }

  const smile = [
    [-0.2, -0.36, 1],
    [0, -0.44, 1.02],
    [0.2, -0.36, 1],
  ];
  tube(head, smile, 0.04, matte(0x5a2320));

  return group;
}

function post(group, [x, z]) {
  add(group, cylinder(0.24, 0.24, 9.4), paint(PLUM), [x, 4.7, z]);
  add(group, cylinder(0.7, 0.8, 0.36), paint(INK), [x, 0.18, z]);
  add(group, sphere(0.5), light(LIME), [x, 9.7, z]);
}

/** The finish of the marathon: the post in front (0) or behind (1). */
export function gate({ side }) {
  const group = new T.Group();
  post(group, POSTS[side]);

  return group;
}

const LINKS = 22;

/** One half of the ribbon: from a post to the middle, a while after the firefly has torn it. */
function half(from, to, time) {
  const length = from.distanceTo(to) / LINKS;
  const points = Array.from({ length: LINKS + 1 }, (_, i) => from.clone().lerp(to, i / LINKS));
  const before = points.map((point, i) =>
    point.clone().sub(new T.Vector3(0.26, 0.05, 0.1).multiplyScalar((i / LINKS) ** 3)),
  );

  for (let step = 0; step < time; step++) {
    for (let i = 1; i <= LINKS; i++) {
      const speed = points[i].clone().sub(before[i]).multiplyScalar(0.975);
      before[i].copy(points[i]);
      points[i].add(speed).add(new T.Vector3(0, -0.009, 0));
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
  canvas.height = 220;
  const pen = canvas.getContext("2d");
  pen.fillStyle = "#ffffff";
  pen.fillRect(0, 0, 2048, 220);
  pen.fillStyle = "#ff5a3c";
  pen.fillRect(0, 0, 2048, 18);
  pen.fillRect(0, 202, 2048, 18);
  pen.fillStyle = "#1f1429";
  pen.font = "800 170px Bricolage";
  pen.textAlign = "center";
  pen.letterSpacing = "60px";
  pen.fillText("FINISH", 1054, 170);
  const texture = new T.CanvasTexture(canvas);
  texture.colorSpace = T.SRGBColorSpace;
  texture.anisotropy = 16;

  return texture;
}

/** The ribbon of the finish. At time 0 it is whole. */
export function tape({ time }) {
  const group = new T.Group();
  const [a, b] = POSTS.map(([x, z]) => new T.Vector3(x, 5.6, z));
  const middle = a.clone().lerp(b, 0.5);
  const mat = new T.MeshStandardMaterial({ map: tapeTexture(), side: T.DoubleSide, roughness: 0.7 });

  for (const [from, start] of [
    [a, 0],
    [b, 1],
  ]) {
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
      side.normalize().multiplyScalar(0.4);

      for (const sign of [1, -1]) {
        place.push(point.x + side.x * sign, point.y + side.y * sign, point.z);
        uv.push(start + ((0.5 - start) * i) / LINKS, sign / 2 + 0.5);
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
  }

  return group;
}

export function pole() {
  const group = new T.Group();
  add(group, cylinder(0.2, 0.2, 14.6), paint(INK), [0, 7.3, 0]);
  add(group, cylinder(0.85, 1, 0.45), paint(PLUM), [0, 0.22, 0]);
  add(group, sphere(0.42), light(LIME), [0, 14.8, 0]);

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
  add(group, geometry, mat, [0.2 + width / 2, 12.2, 0]);

  return group;
}

/** The ferry. Its lowest part is under the water. */
export function ferry() {
  const group = new T.Group();
  const boat = ship();
  boat.scale.setScalar(2.4);
  boat.rotation.y = -0.22;
  boat.position.y = -0.7;
  group.add(boat);

  return group;
}

export function cloud() {
  const group = new T.Group();
  const soft = paint(WHITE, { roughness: 0.8, clearcoat: 0 });
  add(group, sphere(0.55), soft, [-1.2, 0.5, 0]);
  add(group, sphere(0.85), soft, [-0.4, 0.85, 0]);
  add(group, sphere(0.7), soft, [0.6, 0.7, 0]);
  add(group, sphere(0.48), soft, [1.35, 0.45, 0]);
  add(group, box(3.3, 0.7, 0.9, 0.35), soft, [0.05, 0.35, 0]);

  return group;
}
