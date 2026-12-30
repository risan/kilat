// Draws all objects into art/out. `npm run render` draws all, `npm run render logo ship` only these.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { chromium } from "playwright";

const ROOT = join(import.meta.dirname, "..");
const OUT = join(import.meta.dirname, "out");
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".png": "image/png", ".woff2": "font/woff2" };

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
const landmark = { width: 1200, height: 900 };

const pictures = {
  logo: { object: "firefly", width: 1600, height: 1600, turn: [0.02, -0.32, -0.08], down: 0.12, distance: 13.4 },
  jar: { object: "jar", width: 900, height: 1200, turn: [0.1, 0, 0], distance: 13.2, eye: 0.35 },
  printer: { ...landmark, object: "printer", turn: [0.08, -0.22, 0], down: 2, distance: 15, eye: 0.1 },
  city: { ...landmark, object: "city", turn: [0.1, -0.3, 0], down: 2.2, distance: 16, eye: 0.35 },
  ship: { ...landmark, object: "ship", turn: [0.08, 0, 0], down: 2, distance: 16, eye: 0.1 },
  finish: { ...landmark, object: "finish", turn: [0.08, -0.4, 0], down: 2, distance: 15, eye: 0.1 },
  last: { ...landmark, object: "last", turn: [0.08, -0.3, 0], down: 2, distance: 14, eye: 0.1 },
  tree: { ...landmark, object: "tree", turn: [0.1, 0, 0], down: 2.2, distance: 13, eye: 0.35 },
  cloud: { ...landmark, object: "cloud", turn: [0.1, 0, 0], down: 2.2, distance: 13, eye: 0.35 },
};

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
