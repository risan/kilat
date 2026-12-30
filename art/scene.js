import * as T from "three";
import { RoomEnvironment } from "three/addons/environments/RoomEnvironment.js";
import * as creatures from "./creatures.js";
import * as icons from "./icons.js";
import * as journey from "./journey.js";
import { printer } from "./landmarks.js";

const objects = { ...creatures, ...icons, ...journey, printer };

const TILT = (9 / 180) * Math.PI; // How far the camera looks down on the walk.

/** A camera without perspective, so that pictures fit next to each other. `view` is left, right, top and bottom. */
function flatCamera(view) {
  const camera = new T.OrthographicCamera(...view, 1, 500);
  camera.position.set(0, Math.sin(TILT) * 200, Math.cos(TILT) * 200);
  camera.lookAt(0, 0, 0);

  return camera;
}

/** Draws one object on a transparent background and returns the PNG as a data URL. */
window.draw = async ({ object, options, width, height, turn, down = 0, distance, eye = 0, view }) => {
  await document.fonts.load("800 20px Bricolage");
  const renderer = new T.WebGLRenderer({ antialias: true, alpha: true, preserveDrawingBuffer: true });
  renderer.setSize(width, height, false);
  renderer.toneMapping = T.NeutralToneMapping;
  renderer.toneMappingExposure = 1.05;
  renderer.shadowMap.enabled = true;
  renderer.shadowMap.type = T.PCFSoftShadowMap;

  const scene = new T.Scene();
  scene.environment = new T.PMREMGenerator(renderer).fromScene(new RoomEnvironment(), 0.03).texture;
  scene.environmentIntensity = 0.55;

  const sun = new T.DirectionalLight(0xfff3dd, 2.6);
  sun.position.set(-3.5, 6, 5);
  sun.castShadow = true;
  sun.shadow.mapSize.set(2048, 2048);
  sun.shadow.radius = 6;
  sun.shadow.normalBias = 0.03;

  if (view) {
    const middle = (view[0] + view[1]) / 2;
    sun.position.multiplyScalar(12).add(new T.Vector3(middle, 0, 0));
    sun.target.position.x = middle;
    sun.shadow.mapSize.set(8192, 4096);
    Object.assign(sun.shadow.camera, { left: -45, right: 45, top: 24, bottom: -24, far: 300 });
  } else {
    Object.assign(sun.shadow.camera, { left: -4, right: 4, top: 4, bottom: -4 });
  }

  const back = new T.DirectionalLight(0xd8ff7a, 2.2);
  back.position.set(4, 1, -4);
  scene.add(sun, sun.target, back);

  const thing = objects[object](options);

  if (turn) {
    thing.rotation.set(...turn);
  }

  thing.position.y = -down;
  scene.add(thing);

  const camera = view ? flatCamera(view) : new T.PerspectiveCamera(24, width / height, 0.1, 60);

  if (!view) {
    camera.position.set(0, eye, distance);
  }

  renderer.render(scene, camera);
  const url = renderer.domElement.toDataURL("image/png");
  renderer.dispose();
  renderer.forceContextLoss();

  return url;
};
