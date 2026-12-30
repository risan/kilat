// The small pictures of the five steps in the demo.
import * as T from "three";
import { CORAL, INK, add, ball, box, cylinder, light, material, paint, tube } from "./shapes.js";

const PLUM = 0x4a2d63;
const CREAM = 0xfffaf0;
const TEAL = 0x18a587;
const YELLOW = 0xffb62e;
const FLAT = [Math.PI / 2, 0, 0];

/** From one place in the code to another one. */
export function jumpIcon() {
  const group = new T.Group();
  const coral = paint(CORAL);
  add(group, cylinder(0.62, 0.62, 0.3), paint(PLUM), [-1.15, -1.15, 0], FLAT);
  add(group, new T.TorusGeometry(0.62, 0.24, 32, 80), paint(PLUM), [1, -0.95, 0]);
  ball(group, 0.28, light(0xd6f65c), [1, -0.95, 0]);
  const arc = [
    [-1.15, -0.55, 0.1],
    [-1, 0.75, 0.1],
    [0, 1.35, 0.1],
    [0.8, 0.95, 0.1],
  ];
  tube(group, arc, 0.24, coral);
  ball(group, 0.24, coral, arc[0]);
  const head = new T.Shape();
  head.moveTo(-0.52, 0.42);
  head.lineTo(0.52, 0.42);
  head.lineTo(0, -0.34);
  head.closePath();
  const edge = { bevelEnabled: true, bevelSize: 0.14, bevelThickness: 0.14, bevelSegments: 10 };
  add(group, new T.ExtrudeGeometry(head, { depth: 0.2, ...edge }), coral, [0.98, 0.42, 0], [0, 0, 0.2]);

  return group;
}

export function searchIcon() {
  const group = new T.Group();
  const glass = material(0xbfe6ff, { roughness: 0.08, clearcoat: 1 });
  add(group, new T.TorusGeometry(1.02, 0.25, 32, 96), paint(CORAL), [-0.35, 0.4, 0]);
  ball(group, 0.98, glass, [-0.35, 0.4, 0], [1, 1, 0.22]);
  const handle = add(group, new T.CapsuleGeometry(0.29, 1, 12, 32), paint(PLUM), [1.02, -0.97, 0]);
  handle.rotation.z = Math.PI / 4;

  return group;
}

/** A roll of printed paper. */
export function rollIcon() {
  const group = new T.Group();
  const white = paint(CREAM, { roughness: 0.7, clearcoat: 0 });
  add(group, cylinder(0.85, 0.85, 2.5), white, [0, 0.72, -0.3], [0, 0, Math.PI / 2]);

  for (const side of [-1, 1]) {
    add(group, cylinder(0.36, 0.36, 0.12), paint(PLUM), [side * 1.24, 0.72, -0.3], [0, 0, Math.PI / 2]);
  }

  add(group, box(2.5, 2.5, 0.12, 0.05), white, [0, -0.52, 0.5]);

  for (let row = 0; row < 5; row++) {
    const y = 0.45 - row * 0.44;

    if (row % 2 === 0) {
      add(group, box(2.5, 0.42, 0.03, 0.01), paint(0xbfe59a, { clearcoat: 0 }), [0, y, 0.56]);
    }

    add(group, box(0.5, 0.15, 0.06, 0.03), paint(PLUM), [-0.8, y, 0.58]);
    add(group, box(0.95, 0.15, 0.06, 0.03), paint(row === 3 ? CORAL : INK), [0.3 + (row % 2) * 0.12, y, 0.58]);
  }

  return group;
}

export function sheetIcon() {
  const group = new T.Group();
  add(group, box(3, 2.9, 0.3, 0.14), paint(TEAL), [0, 0, 0]);
  add(group, box(2.55, 2.45, 0.1, 0.05), paint(CREAM), [0, 0, 0.14]);
  const bars = [
    [-0.78, 0.8, YELLOW],
    [0, 1.35, CORAL],
    [0.78, 1.9, PLUM],
  ];

  for (const [x, height, color] of bars) {
    add(group, box(0.52, height, 0.46, 0.1), paint(color), [x, -1.05 + height / 2, 0.36]);
  }

  return group;
}

/** Two pages: one line went away, one line is new. */
export function diffIcon() {
  const group = new T.Group();
  const pages = [
    [-0.8, 0.45, -0.25, CORAL],
    [0.72, -0.35, 0.25, TEAL],
  ];

  for (const [x, y, z, color] of pages) {
    const page = new T.Group();
    page.position.set(x, y, z);
    page.rotation.z = x * -0.09;
    group.add(page);
    add(page, box(1.75, 2.35, 0.2, 0.12), paint(CREAM));
    add(page, box(1.75, 0.62, 0.26, 0.1), paint(color), [0, 0.05, 0.02]);

    for (const line of [0.75, -0.65]) {
      add(page, box(1.1, 0.18, 0.08, 0.04), paint(0x9a8aa8), [-0.12, line, 0.12]);
    }

    add(page, box(0.62, 0.17, 0.12, 0.04), paint(0xffffff), [0, 0.05, 0.16]);

    if (color === TEAL) {
      add(page, box(0.17, 0.52, 0.12, 0.04), paint(0xffffff), [0, 0.05, 0.16]);
    }
  }

  return group;
}
