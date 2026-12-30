import * as T from "three";
import { RoomEnvironment } from "three/addons/environments/RoomEnvironment.js";
import * as creatures from "./creatures.js";
import * as landmarks from "./landmarks.js";

const objects = { ...creatures, ...landmarks };

/** Draws one object on a transparent background and returns the PNG as a data URL. */
window.draw = ({ object, options, width, height, turn, down = 0, distance, eye = 0 }) => {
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
  Object.assign(sun.shadow.camera, { left: -4, right: 4, top: 4, bottom: -4 });
  const back = new T.DirectionalLight(0xd8ff7a, 2.2);
  back.position.set(4, 1, -4);
  scene.add(sun, back);

  const thing = objects[object](options);
  thing.rotation.set(...turn);
  thing.position.y = -down;
  scene.add(thing);

  const camera = new T.PerspectiveCamera(24, width / height, 0.1, 60);
  camera.position.set(0, eye, distance);
  renderer.render(scene, camera);
  const url = renderer.domElement.toDataURL("image/png");
  renderer.dispose();
  renderer.forceContextLoss();

  return url;
};
