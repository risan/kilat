document.documentElement.classList.add("js");

const still = matchMedia("(prefers-reduced-motion: reduce)");
const storm = document.querySelector(".storm");
const sky = document.querySelector(".sky");

function strike() {
  storm.classList.remove("struck");
  void storm.offsetWidth; // Without this the animation does not start again.
  storm.classList.add("struck");
}

sky.addEventListener("click", strike);
sky.disabled = still.matches;
strike();

const lanes = [...document.querySelectorAll(".lane")];
let run = 0;

document.getElementById("run").addEventListener("click", () => {
  const current = ++run;
  const factor = document.getElementById("slow").checked ? 10 : 1;
  const start = performance.now();

  function frame(now) {
    if (current !== run) {
      return;
    }

    let waiting = false;

    for (const lane of lanes) {
      const done = Math.min(1, Math.max(0, (now - start) / (lane.dataset.ms * factor)));
      lane.classList.toggle("waiting", done < 1);
      lane.querySelector(".bar b").style.transform = still.matches ? "" : `scaleX(${done})`;
      waiting ||= done < 1;
    }

    if (waiting) {
      requestAnimationFrame(frame);
    }
  }

  frame(start);
});

const tabs = [...document.querySelectorAll('[role="tab"]')];

function show(tab) {
  for (const other of tabs) {
    const chosen = other === tab;
    other.setAttribute("aria-selected", chosen);
    other.tabIndex = chosen ? 0 : -1;
    document.getElementById(other.getAttribute("aria-controls")).classList.toggle("shown", chosen);
  }
}

tabs.forEach((tab, i) => {
  tab.addEventListener("click", () => show(tab));
  tab.addEventListener("keydown", (event) => {
    const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: -1 }[event.key];

    if (next === undefined) {
      return;
    }

    event.preventDefault();
    const target = tabs.at(next % tabs.length);
    show(target);
    target.focus();
  });
});

show(tabs[0]);
