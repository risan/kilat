const $ = (query, root = document) => root.querySelector(query);
const all = (query, root = document) => [...root.querySelectorAll(query)];
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
document.documentElement.classList.add("js");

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
    (row + 1).toLocaleString("en"),
    String(row).padStart(8, "0"),
    `2026-${two(1 + pick(1, 12))}-${two(1 + pick(2, 28))} ${two(12 + pick(3, 11))}:${two(pick(4, 60))}`,
    TOWNS[pick(5, 5)],
    (random(row * 8 + 6) * 30).toFixed(1),
    NOTES[pick(7, 6)],
  ];
}

function drawRows(cells, first, count) {
  const lines = [["1", "id", "time", "station", "thunder", "note"]];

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
const place = { x: 0, y: 0, turn: 0 };
let version = 0;
let paused = still;
let onScreen = false;
let next = "code"; // The step that waits until the demo is on the screen.

function show(scene, file, status, kind) {
  win.dataset.scene = scene;
  $(".tab em").textContent = file;
  info.textContent = status;
  $(".kind").textContent = kind;
  all(".tree li").forEach((li) => li.classList.toggle("on", li.dataset.file === file));
}

function put(x, y, turn) {
  Object.assign(place, { x, y, turn });
  bug.style.transform = `translate(${x}px, ${y}px) rotate(${turn}deg)`;
}

/** Each step is a list of awaits. When another step starts, the next await stops this one. */
function player(mine) {
  const check = () => {
    if (mine !== version) {
      throw "stopped";
    }
  };

  const wait = async (ms) => {
    await new Promise((done) => setTimeout(done, ms));
    check();
  };

  const go = async (target, dx = 0.5, dy = 0.5) => {
    const box = demo.getBoundingClientRect();
    const to = target.getBoundingClientRect();
    const x = to.left - box.left + to.width * dx;
    const y = to.top - box.top + to.height * dy;
    const far = Math.hypot(x - place.x, y - place.y);

    if (far > 4) {
      let turn = Math.atan2(y - place.y, x - place.x) * 180 / Math.PI + 90;
      turn = place.turn + ((turn - place.turn + 540) % 360) - 180;
      bug.classList.add("run");
      const run = bug.animate(
        [
          { transform: `translate(${place.x}px, ${place.y}px) rotate(${place.turn}deg)` },
          { transform: `translate(${place.x}px, ${place.y}px) rotate(${turn}deg)`, offset: 0.18 },
          { transform: `translate(${x}px, ${y}px) rotate(${turn}deg)` },
        ],
        { duration: 260 + far * 0.9, easing: "ease-in-out" },
      );
      put(x, y, turn);
      await run.finished.catch(() => {}); // Another step has stopped the run.
      bug.classList.remove("run");
      check();
    }
  };

  const click = async () => {
    bug.classList.remove("flash");
    void bug.offsetWidth;
    bug.classList.add("flash");
    await wait(260);
  };

  return { wait, go, click, check };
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
    const jump = (part) => {
      thumb.style.transform = `translateY(${part * road}px)`;
      drawRows(cells, 1 + Math.round(part * (ROWS - 25)), 26);
    };
    jump(0);
    show("code", "storm.ts", "Ln 19, Col 1", "TypeScript");

    if (file("flashes.csv").offsetWidth) {
      await go(file("flashes.csv"), 0.86);
      await click();
    }

    show("csv", "flashes.csv", "14,820,001 rows, 5 columns", "Comma");
    await wait(600);
    await go(thumb, -0.8, 0.5);
    const from = place.y;
    bug.classList.add("run");

    for (const start = performance.now(); ;) {
      const part = Math.min(1, (performance.now() - start) / 2200);
      const eased = part * part * (3 - 2 * part);
      jump(eased);
      put(place.x, from + eased * road, 180);
      await wait(16);

      if (part === 1) {
        break;
      }
    }

    bug.classList.remove("run");
    const cell = $("div:nth-child(20) span:last-child", cells);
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
    await go($("#excel tr:nth-child(14) td:nth-child(4)"), 2.2, 0.2);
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
  buttons.forEach((b) => {
    if (b.dataset.step === name) {
      b.setAttribute("aria-current", "true");
    } else {
      b.removeAttribute("aria-current");
    }
  });
  buttons.forEach((b) => b.style.setProperty("--time", { code: "5.6s", search: "6.2s", csv: "8.4s", excel: "5.6s", diff: "5.4s" }[name]));

  try {
    if (still) {
      await steps[name]({ wait: async () => {}, click: async () => {}, check() {}, go: async () => {} });

      return;
    }

    await steps[name](player(mine));
  } catch (stop) {
    if (stop !== "stopped") {
      throw stop;
    }

    return;
  }

  if (!paused) {
    next = names[(names.indexOf(name) + 1) % names.length];
    playNext();
  }
}

function playNext() {
  if (next && onScreen) {
    const name = next;
    next = null;
    play(name);
  }
}

buttons.forEach((b) => {
  b.disabled = false;
  b.addEventListener("click", () => play(b.dataset.step));
});

for (const [name, step] of [["storm.ts", "code"], ["flashes.csv", "csv"], ["rain.xlsx", "excel"]]) {
  file(name).setAttribute("role", "button");
  file(name).addEventListener("click", () => play(step));
}

const pause = $(".pause");

function setPaused(value) {
  paused = value;
  document.body.classList.toggle("still", paused);
  $("span", pause).textContent = paused ? "Play animations" : "Pause animations";
  $("path", pause).setAttribute("d", paused ? "M8 5l11 7-11 7z" : "M9 6v12M15 6v12");
}

pause.addEventListener("click", () => {
  setPaused(!paused);

  if (!paused) {
    const now = buttons.findIndex((b) => b.hasAttribute("aria-current"));
    next = names[(now + 1) % names.length];
    playNext();
  }
});
setPaused(paused);
drawRows(cells, 1, 26);
put(demo.clientWidth * 0.72, demo.clientHeight * 0.62, -20);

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
  }));

  return { li, flies, pen: canvas.getContext("2d"), label: $(".ms", li), text: $(".ms", li).innerHTML, light: 1 };
});
let lit = false;
let begin = null;

function drawJars(now) {
  const slow = $("#slow").checked ? 10 : 1;

  for (const jar of jars) {
    const passed = begin === null ? Infinity : (now - begin) / slow;
    const ready = passed >= +jar.li.dataset.ms;

    if (begin !== null && !ready) {
      jar.light = 0;
      jar.label.innerHTML = `${Math.floor(passed)} <small>ms</small>`;
      jar.counts = true;
    } else {
      jar.light = Math.min(1, jar.light + 0.12);

      if (jar.counts) {
        jar.label.innerHTML = jar.text;
        jar.counts = false;
      }
    }

    const { pen } = jar;
    pen.clearRect(0, 0, 480, 766);

    for (const f of jar.flies) {
      const t = paused ? 0 : now / 1000 * f.pace;
      const x = 58 + f.x * 364 + Math.sin(t + f.turn) * 16;
      const y = 252 + f.y * 440 + Math.cos(t * 0.8 + f.turn * 2) * 18;
      pen.globalAlpha = jar.light * (0.62 + 0.38 * Math.sin(t * 1.7 + f.turn * 3)) + 0.05;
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
  begin = performance.now();
});

/* The walk through one gigabyte */

const km = $("#km");
const big = $(".walk .cells");

function walk() {
  const part = km.value / km.max;
  const row = 1 + Math.round(part * (ROWS - 11));
  const far = row * 0.005;
  drawRows(big, row, 11);
  $(".row b").textContent = `Row ${(part === 1 ? ROWS : row).toLocaleString("en")}`;
  $(".far").textContent = part === 0
    ? "On paper, with 5 mm for each row, you are at the start."
    : part === 1
      ? "On paper, with 5 mm for each row, you walked 74 km. That takes about 15 hours."
      : `On paper, with 5 mm for each row, you are ${far < 1000 ? `${Math.round(far)} m` : `${(far / 1000).toFixed(1)} km`} from the start.`;
  km.setAttribute("aria-valuetext", $(".row b").textContent);
}

km.addEventListener("input", walk);
walk();

/* The collection looks at your pointer. */

if (!still) {
  const bugs = all(".case img");

  $(".case").addEventListener("pointermove", (event) => {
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
