import * as T from "three";
import { CORAL, INK, add, box, cylinder, light, paint, sphere } from "./shapes.js";

const PLUM = 0x4a2d63;
const LIME = 0xc9ee3f;
const CREAM = 0xfff3dc;
const BLUE = 0x3d8fe0;
const WHITE = 0xffffff;
const FLAT = [Math.PI / 2, 0, 0];

export function printer() {
  const group = new T.Group();
  add(group, box(3.4, 1.5, 2.2, 0.3), paint(PLUM), [0, 0.75, 0]);
  add(group, box(3, 0.5, 1.9, 0.2), paint(INK), [-0.05, 1.6, 0]);
  add(group, box(2.2, 0.22, 1.7), paint(LIME), [-0.1, 1.9, 0]);
  add(group, box(1.7, 1.7, 0.1, 0.05), paint(CREAM), [-0.5, 2.5, -0.4], [-0.25, 0, 0]);
  add(group, box(0.16, 0.5, 1.6, 0.06), paint(INK), [1.66, 0.62, 0]);
  add(group, box(0.9, 0.06, 1.3, 0.03), paint(CREAM), [2, 0.46, 0], [0, 0, -0.25]);
  add(group, sphere(0.13), light(LIME), [1.1, 1.15, 1.1]);
  add(group, sphere(0.13), light(CORAL), [0.72, 1.15, 1.1]);

  return group;
}

export function ship() {
  const group = new T.Group();
  const hull = new T.Shape();
  hull.moveTo(-2.3, 1);
  hull.lineTo(2.7, 1);
  hull.quadraticCurveTo(2.3, 0.2, 1.7, 0);
  hull.lineTo(-1.9, 0);
  hull.quadraticCurveTo(-2.3, 0.1, -2.3, 1);
  const edge = { bevelEnabled: true, bevelSize: 0.1, bevelThickness: 0.1, bevelSegments: 8 };
  add(group, new T.ExtrudeGeometry(hull, { depth: 1.1, curveSegments: 24, ...edge }), paint(CORAL), [0, 0.3, -0.55]);
  add(group, box(4.7, 0.16, 1.34, 0.06), paint(WHITE), [0.1, 1.36, 0]);
  add(group, box(3, 0.7, 1, 0.14), paint(WHITE), [-0.2, 1.76, 0]);
  add(group, box(1.9, 0.55, 0.9, 0.14), paint(WHITE), [0.1, 2.36, 0]);

  for (let i = 0; i < 6; i++) {
    add(group, cylinder(0.13, 0.13, 1.06), paint(BLUE), [-1.35 + i * 0.46, 1.78, 0], FLAT);
  }

  add(group, box(0.5, 0.26, 0.94, 0.04), paint(INK), [0.7, 2.42, 0]);
  add(group, cylinder(0.26, 0.3, 0.9), paint(PLUM), [-0.55, 3, 0]);
  add(group, cylinder(0.275, 0.285, 0.22), paint(LIME), [-0.55, 3.12, 0]);

  return group;
}
