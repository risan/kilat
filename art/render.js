// Draws all objects into art/out. `npm run render` draws all, `npm run render logo land` only these.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { chromium } from "playwright";

const ROOT = join(import.meta.dirname, "..");
const OUT = join(import.meta.dirname, "out");
const TYPES = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".json": "application/json",
  ".png": "image/png",
  ".woff2": "font/woff2",
};

const BEETLES = {
  code: 0xff5a3c,
  jump: 0xd63a5e,
  search: 0xffb020,
  caret: 0x3a7bff,
  aim: 0x18a999,
  git: 0xe8457a,
  table: 0x4fae2e,
  chart: 0x8a5cf0,
  page: 0x1ba7d9,
  linux: 0xf2762e,
  save: 0x0f9d78,
  update: 0xc99a12,
};

/** A piece of the walk: left, right, top and bottom in rem. */
function piece(object, view, scale, options) {
  const [left, right, top, bottom] = view;

  return {
    object,
    options,
    view,
    width: Math.round((right - left) * scale),
    height: Math.round((top - bottom) * scale),
  };
}

const icon = { width: 640, height: 640, turn: [0.16, -0.34, 0], distance: 9.2 };

const pictures = {
  logo: { object: "firefly", width: 1600, height: 1600, turn: [0.02, -0.32, -0.08], down: 0.12, distance: 13.4 },
  jar: { object: "jar", width: 900, height: 1200, turn: [0.1, 0, 0], distance: 13.2, eye: 0.35 },
  england: piece("england", [-68, 5, 14.5, -1.5], 32),
  shore: piece("shore", [-2, 16, 14.5, -1.5], 32),
  land: piece("land", [0, 64, 14.5, -1.5], 32),
  printer: { object: "printer", width: 1200, height: 900, turn: [0.08, -0.22, 0], down: 2, distance: 15, eye: 0.1 },
  cloud: { object: "cloud", width: 1200, height: 900, turn: [0.1, 0, 0], down: 2.2, distance: 13, eye: 0.35 },
  ferry: piece("ferry", [-7.5, 8, 9.5, -1], 60),
  pole: piece("pole", [-1.2, 1.2, 15.5, -0.5], 60),
  "gate-0": piece("gate", [-4.4, -2.4, 10.5, -1], 60, { side: 0 }),
  "gate-1": piece("gate", [2.4, 4.4, 10.5, -1], 60, { side: 1 }),
  "walk-12": piece("walker", [-3, 3, 9, -0.5], 80, {}),
  "step-code": { ...icon, object: "jumpIcon" },
  "step-search": { ...icon, object: "searchIcon" },
  "step-csv": { ...icon, object: "rollIcon", distance: 10.2 },
  "step-excel": { ...icon, object: "sheetIcon" },
  "step-diff": { ...icon, object: "diffIcon" },
};

for (let i = 0; i < 16; i++) {
  pictures[`cloth-${i}`] = piece("cloth", [0, 8, 15.5, 9.5], 80, { part: i / 16 });
}

for (let i = 0; i < 14; i++) {
  pictures[`tape-${i}`] = piece("tape", [-7, 9, 9.5, -0.5], 80, { time: Math.round(i * 5 + i * i * 0.35) });
}

for (let i = 0; i < 12; i++) {
  pictures[`walk-${i}`] = piece("walker", [-3, 3, 9, -0.5], 80, { step: i / 12 });
}

// The firefly of the footer: its parts move on the page.
for (const part of ["left", "right", "body", "head", "eyes"]) {
  pictures[`part-${part}`] = { ...pictures.logo, options: { part } };
}

// One beat of the wings.
[0.32, 0.12, -0.14, -0.3, -0.14, 0.12].forEach((flap, i) => {
  const options = { flap, wave: false, look: 0.09, turn: 0.4 };
  pictures[`fly-${i}`] = {
    object: "firefly",
    options,
    width: 640,
    height: 640,
    turn: [0.04, 0.5, 0],
    down: 0.12,
    distance: 13.6,
  };
});

for (const [sign, color] of Object.entries(BEETLES)) {
  const options = { sign, color };
  pictures[`beetle-${sign}`] = {
    object: "beetle",
    options,
    width: 640,
    height: 640,
    turn: [-0.12, 0, 0],
    distance: 11.6,
    eye: 0.2,
  };
}

const server = createServer(async (request, response) => {
  const path = normalize(new URL(request.url, "http://localhost").pathname);

  try {
    const bytes = await readFile(join(ROOT, path));
    response.writeHead(200, { "content-type": TYPES[extname(path)] ?? "application/octet-stream" });
    response.end(bytes);
  } catch {
    response.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const url = `http://127.0.0.1:${server.address().port}/art`;

const names = process.argv.slice(2);
const wanted = names.length ? names : Object.keys(pictures);
const unknown = wanted.filter((name) => !pictures[name]);

if (unknown.length) {
  console.error(`There is no picture ${unknown.join(", ")}. Choose from: ${Object.keys(pictures).join(", ")}`);
  process.exit(1);
}

await mkdir(OUT, { recursive: true });
const browser = await chromium.launch({
  args: ["--use-gl=angle", "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
});
const page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
const errors = [];
page.on("pageerror", (error) => errors.push(error.message));
// Also a broken shader, a missing font and a missing picture.
page.on("console", (message) => message.type() === "error" && errors.push(message.text()));
await page.goto(`${url}/index.html`);
await page.waitForFunction(() => window.draw);

for (const name of wanted) {
  const data = await page.evaluate((picture) => window.draw(picture), pictures[name]);
  await writeFile(join(OUT, `${name}.png`), Buffer.from(data.split(",")[1], "base64"));
}

if (wanted.includes("logo")) {
  await page.goto(`${url}/preview.html`);
  await page.evaluate(() => document.fonts.ready);
  await page.screenshot({ path: join(OUT, "preview.png") });
}

await browser.close();
server.close();

if (errors.length) {
  console.error(`The pictures are not complete:\n${errors.join("\n")}`);
  process.exit(1);
}

console.log(`${wanted.length} pictures in art/out`);
