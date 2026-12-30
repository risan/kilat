// Draws all objects into art/out. `npm run render` draws all, `npm run render logo map` only these.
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

/** A piece of the map: left, right, top and bottom in km. All pieces fit on each other. */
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
  map: piece("map", [-42, 114, 22.5, -11.5], 40),
  post: piece("frontPost", [34, 38.5, 6, -3.5], 80),
  "ferry-0": piece("ferry", [-6, 6, 7, -3], 80, { back: false }),
  "ferry-1": piece("ferry", [-6, 6, 7, -3], 80, { back: true }),
  "step-code": { ...icon, object: "jumpIcon" },
  "step-search": { ...icon, object: "searchIcon" },
  "step-csv": { ...icon, object: "rollIcon", distance: 10.2 },
  "step-excel": { ...icon, object: "sheetIcon" },
  "step-diff": { ...icon, object: "diffIcon" },
};

for (let i = 0; i < 16; i++) {
  pictures[`cloth-${i}`] = piece("cloth", [74, 83, 9.5, 2], 80, { part: i / 16 });
}

for (let i = 0; i < 14; i++) {
  pictures[`tape-${i}`] = piece("tape", [27, 55, 10, -7], 80, { time: Math.round(i * 5 + i * i * 0.35) });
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
