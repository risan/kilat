import * as T from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";
import { CORAL, INK, add, material } from "./shapes.js";

const PLUM = 0x4a2d63;
const LIME = 0xc9ee3f;
const CREAM = 0xfff3dc;
const PEACH = 0xffb08f;
const BLUE = 0x3d8fe0;
const TEAL = 0x1fae93;
const YELLOW = 0xf6b52e;
const WHITE = 0xffffff;
const FLAT = [Math.PI / 2, 0, 0];

const paint = (color, options = {}) =>
  material(color, { roughness: 0.45, clearcoat: 0.5, clearcoatRoughness: 0.3, ...options });
const light = (color) =>
  new T.MeshPhysicalMaterial({ color, emissive: color, emissiveIntensity: 0.45, roughness: 0.4 });
const cylinder = (top, bottom, height) => new T.CylinderGeometry(top, bottom, height, 48);
const sphere = (radius) => new T.SphereGeometry(radius, 48, 32);

function box(width, height, depth, radius = 0.08) {
  const largest = Math.min(radius, width / 2, height / 2, depth / 2);

  return new RoundedBoxGeometry(width, height, depth, 6, largest * 0.98);
}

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

function tower(group, x, z, width, height, color) {
  add(group, box(width, height, width, 0.1), paint(color), [x, height / 2, z]);
  const columns = Math.round(width / 0.3);
  const floors = Math.floor((height - 0.4) / 0.42);

  for (let i = 0; i < columns; i++) {
    for (let j = 0; j < floors; j++) {
      const isDark = (i * 7 + j * 5 + Math.round(x * 9)) % 4 === 0;

      if (!isDark) {
        const place = [x - width / 2 + ((i + 0.5) * width) / columns, 0.42 + j * 0.42, z + width / 2];
        add(group, box(0.13, 0.2, 0.05, 0.02), light(0xffe58a), place);
      }
    }
  }
}

export function city() {
  const group = new T.Group();
  tower(group, -2.7, 0, 0.95, 1.9, TEAL);
  tower(group, -1.75, -0.5, 0.9, 3.2, PLUM);
  tower(group, -0.85, 0.25, 1, 2.4, PEACH);
  tower(group, 0.15, -0.5, 1.1, 3.8, CORAL);
  tower(group, 1.15, 0.25, 0.9, 2, YELLOW);
  tower(group, 2, -0.35, 0.95, 3, BLUE);
  tower(group, 2.9, 0.15, 0.85, 1.5, CREAM);
  // The top of the highest one.
  add(group, box(1.1 * 0.66, 0.5, 1.1 * 0.66), paint(CORAL), [0.15, 4.02, -0.5]);
  add(group, box(1.1 * 0.4, 0.4, 1.1 * 0.4, 0.06), paint(CORAL), [0.15, 4.42, -0.5]);
  add(group, new T.ConeGeometry(0.09, 1.1, 24), paint(CREAM), [0.15, 5.1, -0.5]);

  return group;
}

function waves(group, z, color, lift) {
  const shape = new T.Shape();
  shape.moveTo(-3.4, -0.1);
  shape.lineTo(-3.4, 0.45);

  for (let i = 0; i < 8; i++) {
    const x = -3.4 + i * 0.85;
    shape.quadraticCurveTo(x + 0.425, 0.1 + lift, x + 0.85, 0.45);
  }

  shape.lineTo(3.4, -0.1);
  shape.closePath();
  const edge = { bevelEnabled: true, bevelSize: 0.05, bevelThickness: 0.05 };
  add(
    group,
    new T.ExtrudeGeometry(shape, { depth: 0.5, curveSegments: 16, ...edge }),
    paint(color, { roughness: 0.25 }),
    [0, 0, z - 0.25],
  );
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
    add(group, cylinder(0.13, 0.13, 0.06), paint(BLUE), [-1.35 + i * 0.46, 1.78, 0.51], FLAT);
  }

  add(group, box(0.5, 0.26, 0.06, 0.04), paint(INK), [0.7, 2.42, 0.45]);
  add(group, cylinder(0.26, 0.3, 0.9), paint(PLUM), [-0.55, 3, 0]);
  add(group, cylinder(0.275, 0.285, 0.22), paint(LIME), [-0.55, 3.12, 0]);
  waves(group, 0.95, 0x4aa3ee, 0);
  waves(group, -0.8, 0x2f7fd0, 0.05);

  return group;
}

export function finish() {
  const group = new T.Group();

  for (const x of [-1.9, 1.9]) {
    add(group, cylinder(0.19, 0.19, 3.6), paint(PLUM), [x, 1.8, 0]);
    add(group, cylinder(0.45, 0.5, 0.24), paint(INK), [x, 0.12, 0]);
    add(group, sphere(0.26), light(LIME), [x, 3.78, 0]);
  }

  add(group, box(3.9, 1, 0.24, 0.1), paint(CORAL), [0, 2.95, 0]);

  for (let i = 0; i < 12; i++) {
    for (let j = 0; j < 2; j++) {
      const color = (i + j) % 2 ? INK : WHITE;
      add(group, box(0.29, 0.29, 0.05, 0.01), paint(color), [-1.6 + i * 0.291, 2.81 + j * 0.291, 0.13]);
    }
  }

  return group;
}

/** The flag at the last row. */
export function last() {
  const group = new T.Group();
  add(group, cylinder(0.11, 0.11, 4.2), paint(INK), [-0.9, 2.1, 0]);
  add(group, cylinder(0.5, 0.56, 0.26), paint(PLUM), [-0.9, 0.13, 0]);
  add(group, sphere(0.2), light(LIME), [-0.9, 4.25, 0]);

  const cloth = new T.PlaneGeometry(2.6, 1.5, 60, 20);
  const points = cloth.attributes.position;

  for (let i = 0; i < points.count; i++) {
    const part = (points.getX(i) + 1.3) / 2.6; // 0 at the pole, 1 at the free end
    points.setZ(i, Math.sin(part * 6) * 0.16 * part);
    points.setY(i, points.getY(i) - part * part * 0.12);
  }

  cloth.computeVertexNormals();
  add(group, cloth, paint(CORAL, { side: T.DoubleSide }), [0.45, 3.3, 0]);
  const bolt = new T.Shape(
    [
      [0.17, 0.6],
      [-0.34, -0.08],
      [-0.05, -0.08],
      [-0.18, -0.6],
      [0.34, 0.1],
      [0.04, 0.1],
    ].map((point) => new T.Vector2(...point)),
  );
  const solid = new T.ExtrudeGeometry(bolt, { depth: 0.04, bevelEnabled: false });
  add(group, solid, light(0xe6ff7a), [0.4, 3.28, 0.14]);

  return group;
}

export function tree() {
  const group = new T.Group();
  add(group, cylinder(0.14, 0.2, 1.1), paint(0x8a5230), [0, 0.55, 0]);
  add(group, sphere(0.95), paint(TEAL), [0, 1.75, 0]);
  add(group, sphere(0.6), paint(TEAL), [0.62, 1.35, 0.25]);
  add(group, sphere(0.55), paint(TEAL), [-0.6, 1.4, 0.2]);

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
