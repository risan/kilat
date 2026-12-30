import * as T from "three";
import { RoundedBoxGeometry } from "three/addons/geometries/RoundedBoxGeometry.js";

export const INK = 0x2b2233;
export const CORAL = 0xff5a3c;

export function material(color, options = {}) {
  return new T.MeshPhysicalMaterial({ color, roughness: 0.42, clearcoat: 0.8, clearcoatRoughness: 0.25, ...options });
}

export const paint = (color, options = {}) =>
  material(color, { roughness: 0.45, clearcoat: 0.5, clearcoatRoughness: 0.3, ...options });
export const light = (color) =>
  new T.MeshPhysicalMaterial({ color, emissive: color, emissiveIntensity: 0.45, roughness: 0.4 });
export const cylinder = (top, bottom, height) => new T.CylinderGeometry(top, bottom, height, 48);
export const sphere = (radius) => new T.SphereGeometry(radius, 48, 32);

export function box(width, height, depth, radius = 0.08) {
  const largest = Math.min(radius, width / 2, height / 2, depth / 2);

  return new RoundedBoxGeometry(width, height, depth, 6, largest * 0.98);
}

/** Adds a mesh to the group, with shadows. */
export function add(group, geometry, mat, [x, y, z] = [0, 0, 0], rotation = [0, 0, 0]) {
  const mesh = new T.Mesh(geometry, mat);
  mesh.position.set(x, y, z);
  mesh.rotation.set(...rotation);
  mesh.castShadow = mesh.receiveShadow = true;
  group.add(mesh);

  return mesh;
}

export function ball(group, radius, mat, position, scale = [1, 1, 1]) {
  const mesh = add(group, new T.SphereGeometry(radius, 96, 64), mat, position);
  mesh.scale.set(...scale);

  return mesh;
}

/** A round tube through the points. At its end it has the part `taper` of its radius. */
export function tube(group, points, radius, mat, taper = 1) {
  const steps = 60;
  const sides = 20;
  const curve = new T.CatmullRomCurve3(points.map((point) => new T.Vector3(...point)));
  const geometry = new T.TubeGeometry(curve, steps, radius, sides);
  const position = geometry.attributes.position;
  const vertex = new T.Vector3();

  for (let i = 0; i <= steps; i++) {
    const center = curve.getPointAt(i / steps);
    const size = T.MathUtils.lerp(1, taper, i / steps);

    for (let j = 0; j <= sides; j++) {
      const index = i * (sides + 1) + j;
      vertex.fromBufferAttribute(position, index).sub(center).multiplyScalar(size).add(center);
      position.setXYZ(index, vertex.x, vertex.y, vertex.z);
    }
  }

  geometry.computeVertexNormals();
  const mesh = add(group, geometry, mat);
  mesh.receiveShadow = false;

  return mesh;
}

/* The signs on the shells and in the lamp, drawn on a square of 256. */
const SIGNS = {
  bolt: "M160 14 L62 142 H112 L94 242 L196 108 H142 Z",
  search: "M112 52a58 58 0 1 0 .1 0 M156 154 L206 210",
  git: "M84 74v110 M84 44a24 24 0 1 0 .1 0 M84 180a24 24 0 1 0 .1 0 M176 60a24 24 0 1 0 .1 0 M176 108c0 44-60 34-90 62",
  code: "M88 74 L38 128 L88 182 M168 74 L218 128 L168 182",
  jump: "M44 188c4-84 60-104 150-104 M146 34 L200 84 L146 136",
  caret: "M128 52v152 M92 34c22 0 36 6 36 20c0-14 14-20 36-20 M92 222c22 0 36-6 36-20c0 14 14 20 36 20",
  table: "M44 58h168v140h-168z M44 106h168 M44 152h168 M108 58v140",
  chart: "M58 204v-60 M128 204v-108 M198 204v-156",
  page: "M70 34h78l44 44v144h-122z M102 116h58 M102 162h58",
  linux: "M48 70 L108 126 L48 182 M130 192h78",
  save: "M128 40v104 M80 100 L128 148 L176 100 M48 168v40h160v-40",
  update: "M206 128a78 78 0 1 1-26-58 M186 26v50h-50",
  aim: "M128 62a66 66 0 1 0 .1 0 M128 24v54 M128 178v54 M24 128h54 M178 128h54",
};

/** The sign in red, a wider edge in green and a soft halo in blue. */
export function signTexture(name) {
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1024;
  const pen = canvas.getContext("2d");
  pen.scale(4, 4);
  pen.fillRect(0, 0, 256, 256);
  pen.lineJoin = pen.lineCap = "round";
  const path = new Path2D(SIGNS[name]);
  const isBolt = name === "bolt";

  const draw = (color, extra) => {
    pen.strokeStyle = pen.fillStyle = color;
    pen.lineWidth = (isBolt ? 12 : 25) + extra;

    if (isBolt) {
      pen.fill(path);
    }

    pen.stroke(path);
  };

  pen.filter = "blur(22px)";
  draw("#0000ff", 26);
  pen.filter = "none";
  pen.globalCompositeOperation = "lighter";
  draw("#00ff00", 13);
  draw("#ff0000", 0);
  const texture = new T.CanvasTexture(canvas);
  texture.anisotropy = 16;

  return texture;
}
