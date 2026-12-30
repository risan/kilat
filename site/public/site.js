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
  }));

  return { li, flies, pen: canvas.getContext("2d"), label: $(".ms", li), text: $(".ms", li).innerHTML, light: 1 };
});
let lit = false;
let begin = null; // The start of the race, and how much slower it is.
let slower = 1;

function drawJars() {
  const now = clock();

  for (const jar of jars) {
    const passed = begin === null ? Infinity : (now - begin) / slower;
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
      const t = still ? 0 : now / 1000 * f.pace;
      const x = 58 + f.x * 364 + Math.sin(t + f.turn) * 16;
      const y = 252 + f.y * 440 + Math.cos(t * 0.8 + f.turn * 2) * 18;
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
  slower = $("#slow").checked ? 10 : 1;
});

/* The flight along one gigabyte of paper */

const END = 74.1; // km: 14,820,000 rows of 5 mm
const STOPS = [21.6, 33, 42.2, END];
const SKY = [ // hour, sky, horizon, far hills, near hills, light, night
  [8, [255, 207, 159], [255, 241, 210], [203, 217, 160], [147, 194, 95], 1, 0],
  [11, [143, 211, 255], [226, 246, 255], [169, 219, 160], [111, 191, 98], 1, 0],
  [15.5, [140, 198, 245], [255, 236, 203], [179, 209, 140], [125, 179, 86], 1, 0],
  [18, [138, 75, 143], [255, 154, 107], [167, 98, 127], [109, 63, 102], 0.85, 0.3],
  [20, [27, 16, 38], [84, 50, 112], [66, 41, 90], [47, 29, 68], 0.58, 1],
  [24, [27, 16, 38], [74, 45, 99], [58, 36, 80], [42, 26, 60], 0.58, 1],
];
const scene = $(".scene");
const guide = $(".guide");
const slider = $("#km");
const flyButton = $("#fly");
const clouds = all(".sky img");
const farHills = $(".hills.far");
const nearHills = $(".hills.near");
const paperRows = $(".scene .cells");
const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
const SCALE = 5.6 * rem; // px for each km
let at = 0;
let flight = 0;
let flying = false;

for (const spot of all(".spot")) {
  spot.style.left = `${spot.dataset.km * SCALE}px`;
}

$(".paper").style.width = `${END * SCALE + 5 * rem}px`;

function mix(a, b, part) {
  const between = (from, to) => from + (to - from) * part;

  return Array.isArray(a) ? `rgb(${a.map((v, i) => Math.round(between(v, b[i]))).join(" ")})` : between(a, b).toFixed(2);
}

function setPlace(km) {
  at = km;
  const row = Math.min(ROWS, 1 + Math.round(km / END * ROWS));
  const moved = km * SCALE;
  const width = scene.clientWidth;

  // A walker makes 5 km in an hour.
  const hour = 8 + km / 5;
  const minutes = Math.round(hour * 60);
  const time = `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, "0")}`;
  const later = SKY.findIndex((line) => line[0] > hour);
  const [from, to] = [SKY[later - 1], SKY[later]];
  const part = (hour - from[0]) / (to[0] - from[0]);
  const [sky, low, far, near, light, night] = from.slice(1).map((value, i) => mix(value, to[i + 1], part));

  for (const [name, value] of Object.entries({ x: `${-moved}px`, sky, low, light, night })) {
    scene.style.setProperty(`--${name}`, value);
  }

  farHills.style.backgroundColor = far;
  farHills.style.maskPosition = `${-moved * 0.12}px 100%`;
  nearHills.style.backgroundColor = near;
  nearHills.style.maskPosition = `${-moved * 0.4}px 100%`;

  const day = Math.min(1, (hour - 8) / 11.5);
  $(".sun").style.transform = `translate(${width * (0.3 + 0.42 * day)}px, ${(1 + 26 * day ** 2.4) * rem}px)`;
  clouds.forEach((cloud, i) => {
    const loop = width + 12 * rem;
    const x = width * (0.12 + i * 0.33) - moved * (0.05 + i * 0.02);
    cloud.style.transform = `translateX(${(x % loop + loop) % loop - 10 * rem}px)`;
  });

  $(".count b").textContent = `${km.toFixed(1)} km`;
  $(".nth").textContent = `Row ${row.toLocaleString("en")}`;
  $(".clock").textContent = km === 0
    ? "You start to walk at 8:00"
    : `On foot, ${km === END ? "you arrive at" : "it is now"} ${time}`;
  drawRows(paperRows, Math.min(row, ROWS - 5), 6);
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
  guide.style.transform = "";
  nameButton();
}

/** Flies to each of the places, and rests there for a moment. */
async function flyTo(places) {
  land();
  const mine = flight;
  flying = true;

  for (const to of still ? places.slice(-1) : places) {
    const from = at;
    const time = 700 + Math.abs(to - from) * 75;
    const begun = clock();
    let part = 0;
    guide.classList.toggle("back", to < from);
    guide.classList.add("busy");

    while (part < 1) {
      await nextFrame();

      if (mine !== flight) {
        return;
      }

      part = still ? 1 : Math.min(1, (clock() - begun) / time);
      setPlace(part === 1 ? to : from + (to - from) * part * part * (3 - 2 * part));
      guide.style.transform = `rotate(${Math.sign(to - from) * 64 * part * (1 - part)}deg)`;
    }

    guide.classList.remove("busy");

    if (to !== places.at(-1)) {
      await sleep(1100);
    }

    if (mine !== flight) {
      return;
    }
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

  flyTo(STOPS.filter((km) => km > at));
});

all(".road button").forEach((b) => {
  b.disabled = false;
  b.addEventListener("click", () => {
    setPaused(false);
    flyTo([+b.dataset.km]);
  });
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
        flyTo(STOPS);
      }
    }
  }, { threshold: [0.3, 0.4, 0.5, 0.6, 0.71, 0.8, 0.9] });
  first.observe(scene);
}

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
