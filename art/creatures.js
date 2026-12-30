import * as T from "three";
import { CORAL, INK, add, ball, material, signTexture, tube } from "./shapes.js";

const PLUM = 0x3b2350;
const PEACH = 0xffb08f;

/** A light that is brighter where it faces the viewer. */
function glow(level) {
  const mat = new T.MeshPhysicalMaterial({
    color: 0xc8f03a,
    roughness: 0.28,
    clearcoat: 1,
    clearcoatRoughness: 0.12,
  });

  mat.onBeforeCompile = (shader) => {
    shader.uniforms.level = { value: level };
    shader.fragmentShader = shader.fragmentShader
      .replace("#include <common>", "#include <common>\nuniform float level;")
      .replace(
        "#include <emissivemap_fragment>",
        `float f = pow(clamp(dot(normalize(vNormal), normalize(vViewPosition)), 0., 1.), 1.35);
        totalEmissiveRadiance = mix(vec3(.42, .72, .0), vec3(1.0, .98, .45), f) * level;`,
      );
  };

  return mat;
}

/** Gives the shader the place on the object as `place`. */
function passPlace(shader) {
  shader.vertexShader = shader.vertexShader
    .replace("#include <common>", "#include <common>\nvarying vec3 place;")
    .replace("#include <begin_vertex>", "#include <begin_vertex>\nplace = position;");
}

/** The light in the tail, with a dark lightning bolt on its front. */
function lamp() {
  const mat = new T.MeshPhysicalMaterial({ color: 0xd2f546, roughness: 0.3, clearcoat: 1, clearcoatRoughness: 0.1 });

  mat.onBeforeCompile = (shader) => {
    passPlace(shader);
    shader.uniforms.sign = { value: signTexture("bolt") };
    shader.uniforms.dark = { value: new T.Color(0x2b1638) };
    shader.fragmentShader = shader.fragmentShader
      .replace(
        "#include <common>",
        "#include <common>\nvarying vec3 place; uniform sampler2D sign; uniform vec3 dark; float bolt;",
      )
      .replace(
        "#include <color_fragment>",
        `#include <color_fragment>
        bolt = place.z > 0. ? texture2D(sign, place.xy / 1.62 + .5).r : 0.;
        diffuseColor.rgb = mix(diffuseColor.rgb, dark, bolt);`,
      )
      .replace(
        "#include <emissivemap_fragment>",
        `float f = pow(clamp(dot(normalize(vNormal), normalize(vViewPosition)), 0., 1.), 1.2);
        totalEmissiveRadiance = mix(mix(vec3(.40, .66, .0), vec3(1.0, .96, .42), f) * .9, dark * .25, bolt);`,
      );
  };

  return mat;
}

/** Shows only one part. The others are there only for their shadows. */
function showOnly(group, part, parts) {
  for (const [name, objects] of Object.entries(parts)) {
    if (name !== part) {
      objects.forEach((object) =>
        object.traverse((mesh) => {
          if (mesh.isMesh) {
            mesh.material = mesh.material.clone();
            mesh.material.colorWrite = mesh.material.depthWrite = false;
          }
        }),
      );
    }
  }

  return group;
}

/**
 * The logo and the character of the homepage. `flap` moves the wings, `turn` turns the lamp to the viewer,
 * `part` is one of left, right (wings), body, head and eyes.
 */
export function firefly({ flap = 0, wave = true, look = 0.04, turn = 0, part } = {}) {
  const group = new T.Group();
  const skin = material(CORAL, { roughness: 0.38 });
  const limb = material(INK, { roughness: 0.4 });
  const shell = material(PLUM, { roughness: 0.3 });
  const white = material(0xffffff, { roughness: 0.14 });
  const black = material(0x140c1b, { roughness: 0.06, clearcoat: 1 });
  const cheek = material(0xff8a6b, { roughness: 0.8, clearcoat: 0 });
  const shine = new T.MeshBasicMaterial({ color: 0xffffff });
  const tip = glow(1);
  const thin = new T.MeshPhysicalMaterial({
    color: 0xf6ffe6,
    roughness: 0.1,
    transparent: true,
    opacity: 0.72,
    side: T.DoubleSide,
    clearcoat: 1,
    depthWrite: false,
  });

  const parts = { left: [], right: [], body: [], head: [], eyes: [] };

  const tail = ball(group, 1, lamp(), [0, -1.42, 0.02], [1, 1.02, 0.96]);
  tail.rotation.set(-0.1, -turn * 0.25, 0);
  ball(group, 0.66, skin, [0, -0.48, 0], [1.02, 0.62, 0.92]);
  ball(group, 0.6, shell, [0, -0.2, 0], [1.06, 0.5, 0.98]);

  const head = new T.Group();
  head.position.set(0, 0.78, 0.05);
  group.add(head);
  ball(head, 1.02, skin, [0, 0, 0], [1.12, 0.95, 0.96]);
  ball(head, 0.92, material(PEACH, { roughness: 0.5, clearcoat: 0.3 }), [0, -0.1, 0.17], [1.06, 0.84, 0.94]);
  const smile = [
    [-0.2, -0.4, 0.93],
    [-0.1, -0.48, 0.945],
    [0, -0.505, 0.95],
    [0.1, -0.48, 0.945],
    [0.2, -0.4, 0.93],
  ];
  tube(head, smile, 0.035, material(0x3a1420, { roughness: 0.6 }));

  for (const side of [-1, 1]) {
    const eye = new T.Group();
    eye.position.set(side * 0.43, 0.04, 0.78);
    eye.rotation.set(-0.03, side * 0.38, 0);
    head.add(eye);
    const x = look - side * 0.05;
    ball(eye, 0.36, white, [0, 0, 0], [0.96, 1.12, 0.55]);
    parts.eyes.push(
      ball(eye, 0.245, black, [x, -0.01, 0.13], [0.96, 1.12, 0.42]),
      ball(eye, 0.085, shine, [x + 0.08, 0.11, 0.225], [1, 1, 0.4]),
      ball(eye, 0.04, shine, [x - 0.08, -0.1, 0.225], [1, 1, 0.4]),
    );
    ball(head, 0.15, cheek, [side * 0.76, -0.36, 0.62], [1, 0.62, 0.4]);

    const antenna = [
      [side * 0.3, 0.8, 0.1],
      [side * 0.38, 1.18, 0.14],
      [side * 0.62, 1.46, 0.18],
      [side * 0.86, 1.46, 0.2],
    ];
    tube(head, antenna, 0.075, limb, 0.85);
    ball(head, 0.165, tip, [side * 0.92, 1.44, 0.2]);

    // The dark wing covers, and the thin wings below them.
    const cover = new T.Group();
    cover.position.set(side * 0.32, -0.12, -0.42);
    cover.rotation.set(-0.12, side * -0.3, side * (1.98 + flap * 0.5));
    group.add(cover);
    ball(cover, 0.6, shell, [0, -1.12, 0], [0.78, 1.72, 0.24]);
    const wing = new T.Group();
    wing.position.set(side * 0.34, -0.36, -0.36);
    wing.rotation.set(-0.05, side * -0.2, side * (1.3 + flap));
    group.add(wing);
    ball(wing, 0.6, thin, [0, -1.02, 0], [0.6, 1.5, 0.08]);
    parts[side < 0 ? "left" : "right"].push(cover, wing);

    if (side > 0 && wave) {
      const arm = [
        [0.5, -0.28, 0.3],
        [0.95, -0.4, 0.5],
        [1.26, -0.08, 0.66],
      ];
      tube(group, arm, 0.1, limb, 0.95);
      ball(group, 0.135, limb, [1.28, -0.04, 0.67]);
    } else {
      const arm = [
        [side * 0.5, -0.3, 0.32],
        [side * 0.86, -0.58, 0.56],
        [side * 0.8, -0.86, 0.84],
      ];
      tube(group, arm, 0.1, limb, 0.95);
      ball(group, 0.135, limb, [side * 0.79, -0.9, 0.86]);
    }
  }

  if (part) {
    const eyes = new Set(parts.eyes);
    head.traverse((object) => object.isMesh && !eyes.has(object) && parts.head.push(object));
    parts.body = group.children.filter(
      (object) => object !== head && !parts.left.includes(object) && !parts.right.includes(object),
    );

    return showOnly(group, part, parts);
  }

  return group;
}

/** A shell with a seam, and a sign through which light comes. */
function signShell(sign, color) {
  const mat = material(color, { roughness: 0.3, clearcoat: 1, clearcoatRoughness: 0.15 });

  mat.onBeforeCompile = (shader) => {
    passPlace(shader);
    shader.uniforms.sign = { value: signTexture(sign) };
    shader.uniforms.own = { value: new T.Color(color) };
    shader.uniforms.shade = { value: new T.Color(color).multiplyScalar(0.16) };
    shader.fragmentShader = shader.fragmentShader
      .replace(
        "#include <common>",
        "#include <common>\nvarying vec3 place; uniform sampler2D sign; uniform vec3 shade, own;",
      )
      .replace(
        "#include <color_fragment>",
        `#include <color_fragment>
        vec3 k = place.z > 0. ? texture2D(sign, place.xy / 1.62 + .5).rgb : vec3(0.);
        float seam = place.z > 0. ? 1. - smoothstep(.008, .008 + fwidth(place.x) * 1.5, abs(place.x)) : 0.;
        diffuseColor.rgb = mix(diffuseColor.rgb, shade, max(k.g, seam * .8) * (1. - k.r));
        diffuseColor.rgb = mix(diffuseColor.rgb, vec3(.7, .9, .15), k.r);`,
      )
      .replace(
        "#include <emissivemap_fragment>",
        `totalEmissiveRadiance = mix((own * .6 + vec3(.25, .22, 0.)) * k.b * .55 * (1. - k.g), vec3(.9, 1., .42), k.r);`,
      );
  };

  return mat;
}

/** One of the features: a beetle from above, with a sign on its shell. */
export function beetle({ sign, color }) {
  const group = new T.Group();
  const skin = material(INK, { roughness: 0.35 });
  const white = material(0xffffff, { roughness: 0.15 });
  const black = material(0x120c18, { roughness: 0.05 });
  const shine = new T.MeshBasicMaterial({ color: 0xffffff });
  const tip = glow(0.95);
  ball(group, 1.3, signShell(sign, color), [0, -0.28, 0], [0.93, 1.1, 0.62]);
  ball(group, 0.86, skin, [0, 1.08, -0.02], [1.02, 0.62, 0.62]);

  for (const side of [-1, 1]) {
    ball(group, 0.3, white, [side * 0.5, 1.38, 0.3], [1, 1.05, 0.8]);
    ball(group, 0.17, black, [side * 0.52, 1.46, 0.47], [1, 1, 0.7]);
    ball(group, 0.055, shine, [side * 0.52 + 0.05, 1.53, 0.59]);

    const antenna = [
      [side * 0.22, 1.5, 0],
      [side * 0.3, 1.95, 0.05],
      [side * 0.62, 2.16, 0.1],
      [side * 0.95, 2.05, 0.12],
    ];
    tube(group, antenna, 0.085, skin, 0.85);
    ball(group, 0.165, tip, [side, 2.03, 0.12]);

    // Each leg: where it starts, and how far it goes to the side and up.
    const legs = [
      [0.96, 0.55, 0.5, 0.32],
      [1.08, -0.3, 0.56, -0.02],
      [0.88, -1, 0.46, -0.36],
    ];

    for (const [x, y, out, up] of legs) {
      const leg = [
        [side * x, y, -0.1],
        [side * (x + out * 0.7), y + up * 0.4 + 0.06, -0.02],
        [side * (x + out), y + up - 0.12, -0.12],
      ];
      tube(group, leg, 0.095, skin, 0.8);
    }
  }

  return group;
}

/** A glass jar with a cork. Only the edges and the reflections of the glass are visible. */
export function jar() {
  const group = new T.Group();
  const outline = [
    [0, -2],
    [1.25, -2],
    [1.42, -1.92],
    [1.5, -1.72],
    [1.5, 1],
    [1.42, 1.35],
    [1.14, 1.62],
    [1.1, 1.78],
    [1.2, 1.86],
    [1.2, 2],
    [1.1, 2.04],
  ];
  const smooth = new T.CatmullRomCurve3(
    outline.map(([x, y]) => new T.Vector3(x, y, 0)),
    false,
    "centripetal",
  )
    .getPoints(200)
    .map(({ x, y }) => new T.Vector2(Math.max(0, x), y));
  const glass = new T.MeshPhysicalMaterial({
    color: 0xe9ffd8,
    roughness: 0.06,
    clearcoat: 1,
    transparent: true,
    side: T.DoubleSide,
    depthWrite: false,
    envMapIntensity: 2.2,
  });

  glass.onBeforeCompile = (shader) => {
    shader.fragmentShader = shader.fragmentShader.replace(
      "#include <opaque_fragment>",
      `float edge = 1. - abs(dot(normalize(vNormal), normalize(vViewPosition)));
      float shine = smoothstep(.75, 2.2, dot(outgoingLight, vec3(.33)));
      diffuseColor.a = clamp(.035 + .62 * pow(edge, 3.2) + .75 * shine, 0., .92);
      #include <opaque_fragment>`,
    );
  };

  group.add(new T.Mesh(new T.LatheGeometry(smooth, 160), glass));
  const cork = new T.MeshStandardMaterial({ color: 0xc98a56, roughness: 0.85 });
  const plug = add(group, new T.CylinderGeometry(1.12, 1.04, 0.62, 96), cork, [0, 2.18, 0]);
  const rim = add(group, new T.TorusGeometry(1.06, 0.06, 24, 96), cork, [0, 2.47, 0], [Math.PI / 2, 0, 0]);

  for (const mesh of [plug, rim]) {
    mesh.castShadow = mesh.receiveShadow = false;
  }

  return group;
}
