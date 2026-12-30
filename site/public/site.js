const $ = (query, root = document) => root.querySelector(query);
const all = (query, root = document) => [...root.querySelectorAll(query)];
const calmer = matchMedia("(prefers-reduced-motion: reduce)");
const still = calmer.matches;
calmer.addEventListener("change", () => location.reload());
document.documentElement.classList.add("js");

/* One clock for all animations. It stands still while the visitor has paused the page. */

let paused = false;
let stoppedAt = 0;
let lost = 0;
const waiting = [];
const BREAK = 100; // ms. A longer time between two frames is a break, as in a hidden tab.
const clock = () => (paused ? stoppedAt : performance.now()) - lost;
const resumed = () => new Promise((done) => (paused ? waiting.push(done) : done()));

async function sleep(ms) {
  await new Promise((done) => setTimeout(done, ms));
  await resumed();
}

/** Waits for the next frame, and returns the time since the last one. A break does not count. */
async function nextFrame(seen) {
  const before = clock();
  await new Promise(requestAnimationFrame);
  await resumed();
  await seen();

  return Math.min(BREAK, clock() - before);
}

/** Makes a function that waits until the element is on the screen. */
function gate(element) {
  const queue = [];
  let open = false;
  new IntersectionObserver((entries) => {
    open = entries.at(-1).isIntersecting;

    if (open) {
      queue.splice(0).forEach((done) => done());
    }
  }).observe(element);

  return () => new Promise((done) => (open ? done() : queue.push(done)));
}

/* The styles move a part of the page only while you can see it. */

const seen = new IntersectionObserver((entries) => {
  entries.forEach(({ target, isIntersecting }) => target.classList.toggle("away", !isIntersecting));
});
[".hero", ".scene", "footer"].forEach((name) => seen.observe($(name)));

/* The pictures of the walk load together when it comes near, also the ones that are far to the right. */

const near = new IntersectionObserver((entries) => {
  if (entries.some((entry) => entry.isIntersecting)) {
    near.disconnect();
    $(".scene").classList.add("near");
    all(".scene img").forEach((img) => {
      img.loading = "eager";
    });
  }
}, { rootMargin: "500px" });
near.observe($(".scene"));

/* The rows of the made-up table. The same number always gives the same row. */

const ROWS = 14_820_000;
const TOWNS = ["Bogor", "Depok", "Sumedang", "Cirebon", "Garut"];
const NOTES = ["", "", "", "very bright", "hit a tree", "two at once"];

function random(seed) {
  let x = Math.imul(seed ^ (seed >>> 15), 0x2c1b3c6d);
  x = Math.imul(x ^ (x >>> 12), 0x297a2d39);

  return ((x ^ (x >>> 15)) >>> 0) / 2 ** 32;
}

function cellsOf(row) {
  const pick = (salt, count) => Math.floor(random(row * 8 + salt) * count);
  const two = (number) => String(number).padStart(2, "0");

  return [
    row.toLocaleString("en"),
    String(row).padStart(8, "0"),
    `2026-${two(1 + pick(1, 12))}-${two(1 + pick(2, 28))} ${two(12 + pick(3, 11))}:${two(pick(4, 60))}`,
    TOWNS[pick(5, 5)],
    (random(row * 8 + 6) * 30).toFixed(1),
    NOTES[pick(7, 6)],
  ];
}

function drawRows(cells, first, count) {
  const lines = [["", "id", "time", "station", "thunder", "note"]];

  for (let row = first; row < first + count && row <= ROWS; row++) {
    lines.push(cellsOf(row));
  }

  while (cells.children.length > lines.length) {
    cells.lastChild.remove();
  }

  lines.forEach((line, i) => {
    let div = cells.children[i];

    if (!div) {
      div = document.createElement("div");
      div.className = i ? "" : "head";
      div.append(...line.map(() => {
        const span = document.createElement("span");
        span.append("");

        return span;
      }));
      cells.append(div);
    }

    // The table changes in every frame, so it keeps its elements.
    line.forEach((text, k) => {
      const node = div.children[k].firstChild;

      if (node.data !== text) {
        node.data = text;
      }
    });
  });
}

/* The living copy of Kilat */

const win = $(".win");
const demo = $(".demo");
const demoSeen = gate(demo);
const bug = $(".bug");
const info = $(".info");
const buttons = all(".steps button");
const cells = $("#csv .cells");
const place = { x: 0, y: 0 };
let version = 0;
let run = null;
let onScreen = false;
const PLAY = "M8 5l11 7-11 7z";
const PAUSE = "M9 6v12M15 6v12";
let next = "code"; // The step that waits until the demo is on the screen.

function show(scene, file, status, kind) {
  win.dataset.scene = scene;
  $(".tab em").textContent = file;
  info.textContent = status;
  $(".kind").textContent = kind;
  all(".tree li").forEach((li) => li.classList.toggle("on", li.dataset.file === file));
}

function put(x, y) {
  Object.assign(place, { x, y });
  bug.style.transform = `translate(${x}px, ${y}px)`;
}

/** Each step is a list of awaits. When another step starts, the next await stops this one. */
function player(mine) {
  const check = () => {
    if (mine !== version) {
      throw "stopped";
    }
  };

  const wait = async (ms) => {
    await sleep(ms);
    await demoSeen();
    check();
  };

  const go = async (target, dx = 0.5, dy = 0.5) => {
    const box = demo.getBoundingClientRect();
    const to = target.getBoundingClientRect();
    const x = to.left - box.left + to.width * dx;
    const y = to.top - box.top + to.height * dy;
    const far = Math.hypot(x - place.x, y - place.y);

    if (far > 4) {
      const back = x < place.x;
      const lean = (back ? -1 : 1) * Math.min(18, Math.abs(x - place.x) / 12);
      bug.classList.toggle("back", back);
      bug.classList.add("run");
      run = bug.animate(
        [
          { transform: `translate(${place.x}px, ${place.y}px)` },
          { transform: `translate(${(place.x + x) / 2}px, ${(place.y + y) / 2 - far / 12}px) rotate(${lean}deg)` },
          { transform: `translate(${x}px, ${y}px)` },
        ],
        { duration: 260 + far * 0.9, easing: "ease-in-out" },
      );
      put(x, y);
      await run.finished.catch(() => {}); // Another step has stopped the run.
      check();
      bug.classList.remove("run");
    }
  };

  const click = async () => {
    bug.classList.remove("flash");
    void bug.offsetWidth;
    bug.classList.add("flash");
    await wait(260);
  };

  return { wait, go, click };
}

const file = (name) => $(`.tree [data-file="${name}"]`);

const steps = {
  async code({ wait, go, click }) {
    show("code", "storm.ts", "Ln 19, Col 1", "TypeScript");
    await wait(700);
    await go($("#link"), 0.5, 1.6);
    $("#link").classList.add("linked");
    info.textContent = "Ln 18, Col 20";
    await wait(350);
    await click();
    $("#link").classList.remove("linked");
    show("sound", "sound.ts", "Ln 4, Col 17", "TypeScript");
    await wait(500);
    await go($("#sound .here"), 0.72, 2.2);
    await wait(2300);
  },

  async search({ wait, go, click }) {
    const found = all(".find li");
    const text = $(".field span");
    found.forEach((li) => li.classList.remove("in"));
    text.textContent = $(".find p").textContent = "";
    show("search", "storm.ts", "Ln 19, Col 1", "TypeScript");
    await go($(".field"), 0.92, 1.4);

    for (const letter of "distanceOf") {
      text.textContent += letter;
      await wait(65);
    }

    $(".find p").textContent = "6 matches in 3 files";
    found.forEach((li) => li.classList.add("in"));
    await wait(500);
    await go(found[4], 0.95, 1.4);
    await click();
    await go($("#storm li:nth-child(11)"), 0.5, 1.9);
    await wait(2000);
  },

  async csv({ wait, go, click }) {
    const thumb = $(".thumb");
    const road = $(".track").clientHeight - thumb.clientHeight;
    const fit = Math.floor(cells.clientHeight / cells.firstElementChild.getBoundingClientRect().height) - 1;
    const jump = (part) => {
      thumb.style.transform = `translateY(${part * road}px)`;
      drawRows(cells, 1 + Math.round(part * (ROWS - fit)), fit + 1);
    };
    $(".edit", cells)?.classList.remove("edit");
    jump(0);
    show("code", "storm.ts", "Ln 19, Col 1", "TypeScript");

    if (file("flashes.csv").offsetWidth) {
      await go(file("flashes.csv"), 0.86);
      await click();
    }

    show("csv", "flashes.csv", "14,820,000 rows, 5 columns", "Comma");
    await wait(600);
    await go(thumb, -0.8, 0.5);
    const from = place.y;
    bug.classList.add("run");

    let passed = 0;

    while (passed < 2200) {
      passed = still ? 2200 : Math.min(2200, passed + await nextFrame(demoSeen));
      const part = passed / 2200;
      const eased = part * part * (3 - 2 * part);
      jump(eased);
      put(place.x, from + eased * road);
      await wait(0);
    }

    bug.classList.remove("run");
    const cell = $(`div:nth-child(${fit - 3}) span:last-child`, cells);
    await go(cell, 0.6, 1.5);
    await click();
    cell.classList.add("edit");
    cell.firstChild.data = "";

    for (const letter of "very loud") {
      cell.firstChild.data += letter;
      await wait(75);
    }

    await wait(1300);
  },

  async excel({ wait, go, click }) {
    win.classList.remove("grow");

    if (file("rain.xlsx").offsetWidth) {
      await go(file("rain.xlsx"), 0.86);
      await click();
    }

    show("excel", "rain.xlsx", "14 rows, 3 columns", "Read-only");
    win.classList.add("grow");
    await wait(900);
    await go($(".chart"), 0.35, 0.8);
    await wait(2900);
  },

  async diff({ wait, go, click }) {
    if (file("storm.ts").offsetWidth) {
      await go(file("storm.ts"), 0.86);
      await click();
    }

    show("diff", "storm.ts (changes)", "1 change", "TypeScript");
    await wait(500);
    await go($("#diff ol:last-child li:nth-child(16)"), 0.72, 2.4);
    await wait(3000);
  },
};

const names = Object.keys(steps);

async function play(name) {
  const mine = ++version;
  next = null;
  bug.getAnimations().forEach((a) => a.cancel());
  bug.classList.remove("run");
  $("#link").classList.remove("linked");
  buttons.forEach((b) => b.removeAttribute("aria-current"));
  void win.offsetWidth; // The line of the same step also starts again.
  $(`[data-step="${name}"]`).setAttribute("aria-current", "true");
  buttons.forEach((b) => b.style.setProperty("--time", { code: "5.6s", search: "6.2s", csv: "8.4s", excel: "5.6s", diff: "5.4s" }[name]));

  try {
    if (still) {
      await steps[name]({ wait: async () => {}, click: async () => {}, go: async () => {} });

      return;
    }

    await steps[name](player(mine));
  } catch (stop) {
    if (stop !== "stopped") {
      throw stop;
    }

    return;
  }

  next = names[(names.indexOf(name) + 1) % names.length];
  playNext();
}

function playNext() {
  if (next && onScreen && !paused && !still) {
    const name = next;
    next = null;
    play(name);
  }
}

buttons.forEach((b) => {
  b.disabled = false;
  b.addEventListener("click", () => {
    setPaused(false);
    play(b.dataset.step);
  });
});

for (const [name, step] of [["storm.ts", "code"], ["flashes.csv", "csv"], ["rain.xlsx", "excel"]]) {
  file(name).addEventListener("click", () => $(`[data-step="${step}"]`).click());
}

const pause = $(".pause");
pause.hidden = still; // Then nothing moves by itself.

function setPaused(value) {
  if (value === paused) {
    return;
  }

  if (value) {
    stoppedAt = performance.now();

    if (run?.playState === "running") {
      run.pause();
    }
  } else {
    lost += performance.now() - stoppedAt;
    requestAnimationFrame(startJars);

    if (run?.playState === "paused") {
      run.play();
    }
  }

  paused = value;
  document.body.classList.toggle("still", paused);
  $("span", pause).textContent = paused ? "Play animations" : "Pause animations";
  $("path", pause).setAttribute("d", paused ? PLAY : PAUSE);

  if (paused) {
    setPlace(at); // The table shows the row of the counter.
  } else {
    waiting.splice(0).forEach((done) => done());
    playNext();
  }
}

pause.addEventListener("click", () => setPaused(!paused));
drawRows(cells, 1, 26);
put(demo.clientWidth * 0.72, demo.clientHeight * 0.62);

new IntersectionObserver(([entry]) => {
  onScreen = entry.isIntersecting;
  playNext();
}).observe(demo);

/* Jars: one light is one megabyte. */

const dot = document.createElement("canvas");
dot.width = dot.height = 64;
const paint = dot.getContext("2d");
const glow = paint.createRadialGradient(32, 32, 0, 32, 32, 32);
glow.addColorStop(0, "#ffffe0");
glow.addColorStop(0.16, "#eaff7a");
glow.addColorStop(0.3, "#c8f03a88");
glow.addColorStop(1, "#c8f03a00");
paint.fillStyle = glow;
paint.fillRect(0, 0, 64, 64);

const jars = all(".jar").map((li) => {
  const canvas = $("canvas", li);
  const flies = Array.from({ length: +li.dataset.flies }, (_, i) => ({
    x: random(i * 3 + 1), y: random(i * 3 + 2), turn: random(i * 3 + 3) * 7, pace: 0.4 + random(i + 900),
    away: [0, 0], speed: [0, 0], shy: random(i + 1700), side: random(i + 2600) * 2.4 - 1.2,
  }));
  const jar = { li, canvas, flies, pointer: null, pen: canvas.getContext("2d"), label: $(".ms", li), text: $(".ms", li).innerHTML, light: 1 };

  li.addEventListener("pointermove", (event) => {
    const box = canvas.getBoundingClientRect();
    jar.pointer = [(event.clientX - box.left) / box.width * 480, (event.clientY - box.top) / box.height * 766];
  });
  li.addEventListener("pointerleave", () => {
    jar.pointer = null;
  });

  return jar;
});
let lit = false;
let race = Infinity; // The time since the start of the race.
let drawnAt = 0;
let jarFrame = 0;
const SLOWER = 10;

/** Moves a light a little away from the pointer, and back. Each light has its own fear and its own way out. */
function flee(fly, x, y, pointer) {
  const { away, speed, shy, side } = fly;

  if (!paused && !still) {
    const dx = x + away[0] - (pointer?.[0] ?? Infinity);
    const dy = y + away[1] - (pointer?.[1] ?? Infinity);
    const far = Math.hypot(dx, dy) || 1;
    const scare = 45 + 105 * shy;
    const push = far < scare ? (1 - far / scare) * (0.4 + 1.4 * shy * shy) : 0;
    const angle = push && Math.atan2(dy, dx) + side;
    speed[0] = (speed[0] + push * Math.cos(angle) - away[0] * 0.014) * 0.9;
    speed[1] = (speed[1] + push * Math.sin(angle) - away[1] * 0.014) * 0.9;
    away[0] += speed[0];
    away[1] += speed[1];
  }

  // The glass stops it.
  return [Math.max(44, Math.min(436, x + away[0])), Math.max(222, Math.min(716, y + away[1]))];
}

/** Not more pixels than the screen shows. */
function sizeJars() {
  for (const { canvas, pen } of jars) {
    const scale = Math.min(1, canvas.clientWidth * devicePixelRatio / 480);
    canvas.width = Math.round(480 * scale);
    canvas.height = Math.round(766 * scale);
    pen.setTransform(scale, 0, 0, scale, 0, 0);
  }
}

function drawJars() {
  const now = clock();
  race += Math.min(BREAK, now - drawnAt);
  drawnAt = now;

  for (const jar of jars) {
    const passed = race / SLOWER;

    if (passed < +jar.li.dataset.ms) {
      jar.light = 0;
      jar.label.innerHTML = `${Math.floor(passed)} <small>ms</small>`;
      jar.counts = true;
    } else {
      jar.light = Math.min(1, jar.light + (paused ? 0 : 0.12));

      if (jar.counts) {
        jar.label.innerHTML = jar.text;
        jar.counts = false;
      }
    }

    const { pen } = jar;
    pen.clearRect(0, 0, 480, 766);

    for (const f of jar.flies) {
      const t = still ? 0 : now / 1000 * f.pace;
      const [x, y] = flee(
        f, 58 + f.x * 364 + Math.sin(t + f.turn) * 16, 252 + f.y * 440 + Math.cos(t * 0.8 + f.turn * 2) * 18, jar.pointer,
      );
      pen.globalAlpha = jar.light * (0.75 + 0.2 * Math.sin(t * 1.7 + f.turn * 3)) + 0.05;
      pen.drawImage(dot, x - 24, y - 24, 48, 48);
    }
  }

  // Without motion, only a race needs more pictures.
  if (lit && !paused && (!still || jars.some((jar) => jar.light < 1))) {
    jarFrame = requestAnimationFrame(drawJars);
  }
}

function startJars() {
  if (lit) {
    cancelAnimationFrame(jarFrame);
    sizeJars();
    drawJars();
  }
}

new IntersectionObserver(([entry]) => {
  lit = entry.isIntersecting;
  startJars();
}).observe($(".jars"));
addEventListener("resize", startJars);

$("#start").addEventListener("click", () => {
  setPaused(false);
  race = 0;
  drawnAt = clock();
  startJars();
});

/* The walk along one gigabyte of paper. The walker stays in place, and the world moves. --km is the length of 1 km. */

const END = 74.1; // km: 14,820,000 rows of 5 mm
const FINISH = 42.2;
const REST = 43; // Just behind the ribbon.
const PACE = 5; // km in an hour
const scene = $(".scene");
const sceneSeen = gate(scene);
const worlds = all(".world");
const hills = $(".hills");
const swell = $(".swell");
const clouds = all(".sky img").map((img, i) => [img, [48, 96, 74][i]]);
const guide = $(".guide");
const sun = $(".sun");
const slider = $("#km");
const walkButton = $("#walk");
const paperRows = $(".scene .cells");
let at = 0;
let walk = 0;
let walking = false;
let drawn = 0; // When the slow parts were drawn.

// The hour, then the colours of the sky, the horizon, the sea, the deep sea and the far hills, and how dark it is.
const COLOURS = ["--sky", "--low", "--sea", "--deep", "--hill"];
const DAY = [
  [8, "#7cc1f6", "#fff1e0", "#4096dc", "#1e62b4", "#6fae8a", 0],
  [11, "#3f9df2", "#c4e6ff", "#2f86d8", "#1757a8", "#5fa57c", 0],
  [15.5, "#3f9df2", "#c4e6ff", "#2f86d8", "#1757a8", "#5fa57c", 0],
  [17.2, "#7a9fe0", "#ffdcc0", "#4482c4", "#1f5499", "#6b9a72", 0.05],
  [18.6, "#a5679f", "#ffa06e", "#8a5f96", "#3f3f83", "#5b6472", 0.35],
  [19.8, "#43296b", "#b9577a", "#40357a", "#241f55", "#33385a", 0.75],
  [21, "#150f36", "#372a63", "#1d2154", "#101233", "#1b2542", 1],
  [23, "#0f0b2a", "#2a2154", "#181b49", "#0d0f2b", "#161f39", 1],
];

function mixed(from, to, part) {
  const parts = [1, 3, 5].map((i) => {
    const [a, b] = [from, to].map((colour) => parseInt(colour.slice(i, i + 2), 16));

    return Math.round(a + (b - a) * part);
  });

  return `rgb(${parts})`;
}

function setTime(hour) {
  const i = DAY.findIndex(([next]) => hour < next);
  const [from, to] = [DAY[i - 1], DAY[i]];
  const part = (hour - from[0]) / (to[0] - from[0]);
  COLOURS.forEach((name, n) => scene.style.setProperty(name, mixed(from[n + 1], to[n + 1], part)));
  scene.style.setProperty("--night", (from[6] + (to[6] - from[6]) * part).toFixed(3));

  // The sun goes down at 19:15.
  const way = (hour - 6.5) / 12.75;
  sun.style.translate = `${6 + way * 74}cqw calc(17rem - ${Math.sin(Math.min(1.1, way) * Math.PI)} * var(--high))`;
}

for (let i = 0; i < 34; i++) {
  const bit = document.createElement("i");
  const angle = random(i + 700) * Math.PI * 2;
  const far = 3 + random(i + 800) * 7;
  bit.style.background = ["#ff5a3c", "#d6f65c", "#ffffff", "#ffb62e"][i % 4];
  bit.style.setProperty("--dx", `${(Math.cos(angle) * far + 2).toFixed(1)}rem`);
  bit.style.setProperty("--dy", `${(Math.sin(angle) * far * 0.8 - 1).toFixed(1)}rem`);
  bit.style.setProperty("--r", `${Math.round(random(i + 900) * 900 - 450)}deg`);
  $(".bits").append(bit);
}

/** Kilat is at the last row as soon as the walk begins. */
function sendGuide(ahead) {
  if (guide.classList.contains("ahead") === ahead) {
    return;
  }

  guide.classList.toggle("ahead", ahead);
  guide.classList.toggle("back", !ahead);
  guide.classList.toggle("dash", !still && !paused);
}

const landGuide = () => guide.classList.remove("dash", "back");
guide.addEventListener("transitionend", landGuide);
guide.addEventListener("transitioncancel", landGuide);

/** `exact` also draws the light and the table. They need more work, so between two stops every third frame does. */
function setPlace(km, exact = true) {
  at = km;
  const row = Math.min(ROWS, 1 + Math.round(km / END * ROWS));
  const minutes = Math.round((8 + km / PACE) * 60);
  const time = `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}`;
  worlds.forEach((world) => {
    world.style.translate = `calc(${-km} * var(--km))`;
  });
  hills.style.translate = `calc(${(30 - km) * 0.35} * var(--km))`;
  swell.style.translate = `calc(-1 * mod(${km * 0.6} * var(--km), 6rem))`;
  clouds.forEach(([img, x]) => {
    img.style.translate = `mod(${x - km * 1.1}rem, 100cqw + 9rem)`;
  });
  sendGuide(km > 0);

  if (exact || performance.now() - drawn > 45) {
    drawn = performance.now();
    setTime(8 + km / PACE);
    drawRows(paperRows, Math.min(row, ROWS - 3), 4);
  }

  if (scene.classList.contains("torn") !== km >= FINISH) {
    scene.classList.toggle("torn", km >= FINISH);
    scene.classList.toggle("tears", km >= FINISH && !paused);
  }

  $(".clock").textContent = time;
  $(".where").textContent = `${km.toFixed(1)} km, row ${row.toLocaleString("en")}`;
  slider.value = Math.round(km * 1000);
  slider.setAttribute("aria-valuetext", `${time}, ${km.toFixed(1)} km, row ${row.toLocaleString("en")}`);
}

function nameButton() {
  $("span", walkButton).textContent = walking ? "Stop" : at === END ? "Walk again" : "Walk to the last row";
  $("path", walkButton).setAttribute("d", walking ? PAUSE : PLAY);
}

function stand() {
  walk++;
  walking = false;
  scene.classList.remove("walks");
  setPlace(at);
  nameButton();
}

async function walkTo(to) {
  stand();
  const mine = walk;
  walking = true;
  nameButton();
  scene.classList.toggle("turned", to < at);

  /** Calls `draw` with the part of the time that has passed. Returns false when another walk has begun. */
  const during = async (ms, draw) => {
    let passed = 0;

    while (passed < ms) {
      passed = still ? ms : Math.min(ms, passed + await nextFrame(sceneSeen));

      if (mine !== walk) {
        return false;
      }

      draw(passed / ms);
    }

    return true;
  };

  const go = (from, stop) => {
    scene.classList.add("walks");

    // Slower at both ends.
    return during(700 + Math.abs(stop - from) * 125, (part) => (
      part === 1 ? setPlace(stop) : setPlace(from + (stop - from) * (part - Math.sin(part * Math.PI * 2) / 8), false)
    ));
  };

  if (at < FINISH && to > REST) {
    // After the marathon, a short rest: time to see how the ribbon breaks.
    if (!await go(at, REST)) {
      return;
    }

    scene.classList.remove("walks");

    if (!await during(1000, () => {})) {
      return;
    }
  }

  if (await go(at, to)) {
    stand();
  }
}

slider.addEventListener("input", () => {
  const km = slider.value / 1000;
  stand();
  scene.classList.toggle("turned", km < at);
  setPlace(km);
  nameButton();
});

walkButton.addEventListener("click", () => {
  if (walking) {
    stand();

    return;
  }

  setPaused(false);

  if (at === END) {
    // The firefly is at the start at once, so that you see it leave.
    guide.style.transition = "none";
    setPlace(0);
    landGuide();
    void guide.offsetWidth;
    guide.style.transition = "";
  }

  walkTo(END);
});

all(".road button").forEach((button) => {
  button.disabled = false;
  button.addEventListener("click", () => {
    setPaused(false);
    walkTo(+button.dataset.km);
  });
});
setPlace(0);

if (!still) {
  // The first walk starts by itself, when most of the picture is on the screen.
  const first = new IntersectionObserver(([entry]) => {
    const seen = entry.intersectionRect.height / Math.min(scene.clientHeight, innerHeight);

    if (seen > 0.7) {
      first.disconnect();

      if (!paused && at === 0 && walk === 0) {
        walkTo(END);
      }
    }
  }, { threshold: [0.3, 0.4, 0.5, 0.6, 0.71, 0.8, 0.9] });
  first.observe(scene);
}

/* The collection looks at your pointer. */

if (!still) {
  const bugs = all(".case img");

  $(".case").addEventListener("pointermove", (event) => {
    if (paused) {
      return;
    }

    for (const img of bugs) {
      const box = img.getBoundingClientRect();
      const x = event.clientX - box.left - box.width / 2;
      const y = event.clientY - box.top - box.height / 2;
      const angle = Math.atan2(x, -y) * 180 / Math.PI;
      img.style.rotate = Math.hypot(x, y) < 30 ? "0deg" : `${Math.max(-32, Math.min(32, angle / 3))}deg`;
    }
  });
}

/* The firefly at the end looks at your pointer, leans to it, and beats its wings while the pointer moves. */

if (!still) {
  const pet = $(".pet");
  const footer = $("footer");
  let calm = 0;

  const look = (x, y) => {
    pet.style.setProperty("--x", x.toFixed(3));
    pet.style.setProperty("--y", y.toFixed(3));
  };

  footer.addEventListener("pointermove", (event) => {
    if (paused) {
      return;
    }

    const box = pet.getBoundingClientRect();
    const x = (event.clientX - box.left - box.width / 2) / box.width;
    const y = (event.clientY - box.top - box.height * 0.4) / box.height;
    const far = Math.max(1, Math.hypot(x, y));
    look(x / far, y / far);
    pet.classList.add("awake");
    clearTimeout(calm);
    calm = setTimeout(() => pet.classList.remove("awake"), 500);
  });
  footer.addEventListener("pointerleave", () => paused || look(0, 0));
}

/* A link to an answer also opens it. */

function openAnswer(hash) {
  const answer = hash.length > 1 && document.getElementById(hash.slice(1));

  if (answer?.tagName === "DETAILS") {
    answer.open = true;
  }
}

all('a[href^="#"]').forEach((a) => a.addEventListener("click", () => openAnswer(a.hash)));
openAnswer(location.hash);
