const $ = (query, root = document) => root.querySelector(query);
const all = (query, root = document) => [...root.querySelectorAll(query)];
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
document.documentElement.classList.add("js");

/* One clock for all animations. It stands still while the visitor has paused the page. */

let paused = false;
let stoppedAt = 0;
let lost = 0;
const waiting = [];
const clock = () => (paused ? stoppedAt : performance.now()) - lost;
const resumed = () => new Promise((done) => (paused ? waiting.push(done) : done()));

async function sleep(ms) {
  await new Promise((done) => setTimeout(done, ms));
  await resumed();
}

async function nextFrame() {
  await new Promise(requestAnimationFrame);
  await resumed();
}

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

  cells.replaceChildren(...lines.map((line, i) => {
    const div = document.createElement("div");
    div.className = i ? "" : "head";
    div.append(...line.map((text) => Object.assign(document.createElement("span"), { textContent: text })));

    return div;
  }));
}

/* The living copy of Kilat */

const win = $(".win");
const demo = $(".demo");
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

    const start = clock();
    let part = 0;

    while (part < 1) {
      part = still ? 1 : Math.min(1, (clock() - start) / 2200);
      const eased = part * part * (3 - 2 * part);
      jump(eased);
      put(place.x, from + eased * road);
      await wait(16);
    }

    bug.classList.remove("run");
    const cell = $(`div:nth-child(${fit - 3}) span:last-child`, cells);
    await go(cell, 0.6, 1.5);
    await click();
    cell.classList.add("edit");
    cell.textContent = "";

    for (const letter of "very loud") {
      cell.textContent += letter;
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

    if (run?.playState === "paused") {
      run.play();
    }
  }

  paused = value;
  document.body.classList.toggle("still", paused);
  $("span", pause).textContent = paused ? "Play animations" : "Pause animations";
  $("path", pause).setAttribute("d", paused ? PLAY : PAUSE);

  if (!paused) {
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
  canvas.width = 480;
  canvas.height = 766;
  const flies = Array.from({ length: +li.dataset.flies }, (_, i) => ({
    x: random(i * 3 + 1), y: random(i * 3 + 2), turn: random(i * 3 + 3) * 7, pace: 0.4 + random(i + 900),
    away: [0, 0], speed: [0, 0],
  }));
  const jar = { li, flies, pointer: null, pen: canvas.getContext("2d"), label: $(".ms", li), text: $(".ms", li).innerHTML, light: 1 };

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
let begin = null; // The start of the race.
const SLOWER = 10;
const SCARE = 130; // How near the pointer may come.

/** Moves a light away from the pointer, and slowly back when the pointer has gone. */
function flee(fly, x, y, pointer) {
  const { away, speed } = fly;

  if (!paused && !still) {
    const dx = x + away[0] - (pointer?.[0] ?? Infinity);
    const dy = y + away[1] - (pointer?.[1] ?? Infinity);
    const far = Math.hypot(dx, dy) || 1;
    const push = far < SCARE ? (1 - far / SCARE) * 5 : 0;
    speed[0] = (speed[0] + (push && dx / far * push) - away[0] * 0.008) * 0.88;
    speed[1] = (speed[1] + (push && dy / far * push) - away[1] * 0.008) * 0.88;
    away[0] += speed[0];
    away[1] += speed[1];
  }

  // The glass stops it.
  return [Math.max(44, Math.min(436, x + away[0])), Math.max(222, Math.min(716, y + away[1]))];
}

function drawJars() {
  const now = clock();

  for (const jar of jars) {
    const passed = begin === null ? Infinity : (now - begin) / SLOWER;
    const ready = passed >= +jar.li.dataset.ms;

    if (begin !== null && !ready) {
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

  if (lit) {
    requestAnimationFrame(drawJars);
  }
}

new IntersectionObserver(([entry]) => {
  const start = entry.isIntersecting && !lit;
  lit = entry.isIntersecting;

  if (start) {
    requestAnimationFrame(drawJars);
  }
}).observe($(".jars"));

$("#start").addEventListener("click", () => {
  setPaused(false);
  begin = clock();
});

/* The flight along one gigabyte of paper */

const END = 74.1; // km: 14,820,000 rows of 5 mm
const FRANCE = 33;
const FINISH = 42.2;
const scene = $(".scene");
const world = $(".world");
const guide = $(".guide");
const slider = $("#km");
const flyButton = $("#fly");
const paperRows = $(".scene .cells");
let at = 0;
let flight = 0;
let flying = false;

/** Puts something on the map: `x` along the paper and `y` up from it, in km. */
function pin(element, x, y) {
  element.style.left = `calc(${x} * var(--k))`;
  element.style.bottom = `calc(${y + 11.5} * var(--k))`;
}

all(".world > [data-x]").forEach((name) => pin(name, +name.dataset.x, +name.dataset.y));
all(".sign").forEach((sign) => {
  sign.style.left = `calc(${sign.dataset.km} * var(--k))`;
});

for (const [x, y] of [[4, 15], [12, 18], [24, 15.5], [27, 6.4], [9, 6.6], [18, 5.6], [5, -3.4], [14, -5.6], [22, -3], [29, -8.8], [37, -9.6], [3.5, -9.8], [-12, 17], [-24, 15]]) {
  const wave = document.createElement("i");
  pin(wave, x, y);
  wave.style.animationDelay = `${-random(x * 10 + 400) * 5}s`;
  $(".waves").append(wave);
}

for (let i = 0; i < 34; i++) {
  const bit = document.createElement("i");
  const angle = random(i + 700) * Math.PI * 2;
  const far = 3 + random(i + 800) * 6;
  bit.style.background = ["#ff5a3c", "#d6f65c", "#ffffff", "#ffb62e"][i % 4];
  bit.style.setProperty("--dx", (Math.cos(angle) * far + 2).toFixed(1));
  bit.style.setProperty("--dy", (Math.sin(angle) * far * 0.8 + 2).toFixed(1));
  bit.style.setProperty("--r", `${Math.round(random(i + 900) * 900 - 450)}deg`);
  $(".bits").append(bit);
}

function whereIs(km) {
  if (km === END) {
    return "The last row";
  }

  if (km < 0.5) {
    return "In England";
  }

  return km < FRANCE ? "Above the sea" : "In France";
}

function setPlace(km) {
  at = km;
  const row = Math.min(ROWS, 1 + Math.round(km / END * ROWS));
  const k = $(".map").clientWidth / 156;
  const width = scene.clientWidth;
  // At the end, it stops next to the flag.
  guide.style.translate = `${(km - 3.6 * Math.max(0, (km - 60) / (END - 60)) ** 2) * k}px`;

  if (world.classList.contains("torn") !== km >= FINISH) {
    world.classList.toggle("torn", km >= FINISH);
    world.classList.toggle("tears", km >= FINISH && !paused);
  }

  // On a small screen, the map moves, and shows the printer first and the flag last. A sign with the focus stays visible.
  const focused = $(".sign:focus-visible");
  const shown = focused ? +focused.dataset.km : km;
  const fits = width >= 91 * k;
  world.style.transform = fits ? "" : `translateX(${Math.min(8.4 * k, Math.max(width - 83.5 * k, width * 0.42 - shown * k))}px)`;

  $(".count b").textContent = `${km.toFixed(1)} km`;
  $(".nth").textContent = `Row ${row.toLocaleString("en")}`;
  $(".where").textContent = whereIs(km);
  drawRows(paperRows, Math.min(row, ROWS - 3), 4);
  nameButton();
  slider.value = Math.round(km * 1000);
  slider.setAttribute("aria-valuetext", `${km.toFixed(1)} km, row ${row.toLocaleString("en")}`);
}

function nameButton() {
  $("span", flyButton).textContent = flying ? "Stop" : at === END ? "Fly again" : "Fly to the last row";
  $("path", flyButton).setAttribute("d", flying ? PAUSE : PLAY);
}

function land() {
  flight++;
  flying = false;
  guide.classList.remove("busy", "back");
  guide.style.rotate = "";
  nameButton();
}

async function flyTo(to) {
  land();
  const mine = flight;
  const from = at;
  const time = 700 + Math.abs(to - from) * 60;
  const begun = clock();
  let part = 0;
  flying = true;
  guide.classList.toggle("back", to < from);
  guide.classList.add("busy");

  while (part < 1) {
    await nextFrame();

    if (mine !== flight) {
      return;
    }

    part = still ? 1 : Math.min(1, (clock() - begun) / time);
    setPlace(part === 1 ? to : from + (to - from) * part * part * (3 - 2 * part));
    guide.style.rotate = `${Math.sign(to - from) * 64 * part * (1 - part)}deg`;
  }

  land();
}

slider.addEventListener("input", () => {
  const km = slider.value / 1000;
  land();
  guide.classList.toggle("back", km < at);
  setPlace(km);
});

flyButton.addEventListener("click", () => {
  if (flying) {
    land();

    return;
  }

  setPaused(false);

  if (at === END) {
    setPlace(0);
  }

  flyTo(END);
});

all(".sign").forEach((sign) => {
  sign.disabled = false;
  sign.addEventListener("click", () => {
    setPaused(false);
    flyTo(+sign.dataset.km);
  });
  sign.addEventListener("focus", () => setPlace(at));
  sign.addEventListener("blur", () => setPlace(at));
});
addEventListener("resize", () => setPlace(at));
setPlace(0);

if (!still) {
  // The first flight starts by itself, when most of the picture is on the screen.
  const first = new IntersectionObserver(([entry]) => {
    const seen = entry.intersectionRect.height / Math.min(scene.clientHeight, innerHeight);

    if (seen > 0.7) {
      first.disconnect();

      if (!paused && at === 0 && flight === 0) {
        flyTo(END);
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

/* A link to an answer also opens it. */

function openAnswer(hash) {
  const answer = hash.length > 1 && document.getElementById(hash.slice(1));

  if (answer?.tagName === "DETAILS") {
    answer.open = true;
  }
}

all('a[href^="#"]').forEach((a) => a.addEventListener("click", () => openAnswer(a.hash)));
openAnswer(location.hash);
