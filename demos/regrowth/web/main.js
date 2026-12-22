import init, { Slide } from "./pkg/regrowth.js";
import { TISSUES, drawGhost, drawPart, grain } from "./tissues.js";

const PARTS = 8;
const GROWN = 4;
const [RAISED, FALLEN, BORN, GREW, HURT, STOPPED] = [0, 1, 2, 3, 4, 5];
// Actors stop within a fraction of a millisecond of each other. The page
// shows them in the order they stopped, but this far apart, in seconds.
const APART = 0.09;

const still = matchMedia("(prefers-reduced-motion: reduce)");
const list = new Intl.ListFormat("en", { type: "conjunction" });
const named = (cells) => {
  const sorted = [...cells].sort((a, b) => a - b).map((cell) => `${cell + 1}`);
  return `${sorted.length === 1 ? "part" : "parts"} ${list.format(sorted)}`;
};
const capital = (text) => text[0].toUpperCase() + text.slice(1);

await init();
const slide = new Slide();
const { allowance, span } = slide;
const minute = span === 60 ? "a minute" : `${span} seconds`;
document.getElementById("limit").textContent =
  `A supervisor replaces the same part ${allowance} times within ${minute}. If it fails once more, the whole tissue is started again.`;

const button = (cell, label) => {
  const it = document.createElement("button");
  it.type = "button";
  it.innerHTML = `<b>${cell + 1}</b>`;
  it.setAttribute("aria-label", label);
  return it;
};

const texture = grain();
const tissues = [...document.querySelectorAll(".tissue")].map((section, nth) => {
  const canvas = section.querySelector("canvas");
  const keys = Array.from({ length: PARTS }, (_, cell) => {
    const key = button(cell, `Hurt part ${cell + 1}`);
    key.append(document.createElement("span"));
    key.addEventListener("click", () => slide.poke(nth, cell));
    return key;
  });
  section.querySelector(".parts").append(...keys);
  const tissue = {
    nth,
    look: TISSUES[nth],
    canvas,
    c: canvas.getContext("2d"),
    keys,
    says: section.querySelector(".says"),
    // What the actors said: the stage of each part and when it was born.
    stage: Array(PARTS).fill(null),
    born: Array(PARTS).fill(0),
    // How much of that is shown by now, from 0 to 1.
    shown: Array(PARTS).fill(null),
    parts: Array(PARTS).fill(null),
    ghosts: [],
    over: null,
    struck: new Set(),
    // The parts that were hurt and those that stopped or came back since the
    // tissue was last whole.
    wound: { hurt: new Set(), lost: new Set(), used: 0, renewed: false },
    whole: false,
  };
  const find = (event) => {
    const box = canvas.getBoundingClientRect();
    const [x, y] = [(event.clientX - box.left) * devicePixelRatio, (event.clientY - box.top) * devicePixelRatio];
    const hit = tissue.parts.findLastIndex((part) => part && tissue.c.isPointInPath(part.path, x, y));
    return hit < 0 ? null : hit;
  };
  canvas.addEventListener("pointermove", (event) => {
    tissue.over = find(event);
    canvas.classList.toggle("over", tissue.over !== null);
  });
  canvas.addEventListener("pointerleave", () => (tissue.over = null));
  canvas.addEventListener("click", (event) => {
    const cell = find(event);
    if (cell !== null) slide.poke(nth, cell);
  });
  new ResizeObserver(([{ contentRect }]) => {
    canvas.width = canvas.height = Math.round(contentRect.width * devicePixelRatio);
  }).observe(canvas);
  return tissue;
});

document.querySelector(".all").append(
  ...Array.from({ length: PARTS }, (_, cell) => {
    const key = button(cell, `Hurt part ${cell + 1} of all three`);
    key.addEventListener("click", () => tissues.forEach((it) => slide.poke(it.nth, cell)));
    return key;
  }),
);

/** Says what has happened to a tissue, in words. */
const tell = (tissue) => {
  const { hurt, lost, used, renewed } = tissue.wound;
  const whole = tissue.stage.every((stage) => stage !== null);
  if (hurt.size === 0) {
    tissue.says.textContent = whole ? "All eight are alive." : "Growing.";
    return;
  }
  const failed = `${capital(named(hurt))} failed`;
  if (renewed) {
    tissue.says.textContent = `${failed} once too often, so this supervisor gave up. Its own supervisor stopped the tissue and started a new one.`;
    return;
  }
  const spared = tissue.stage.map((_, cell) => cell).filter((cell) => !lost.has(cell));
  const kept = spared.length > 0 ? ` ${capital(named(spared))} never stopped.` : " None were spared.";
  if (!whole) {
    tissue.says.textContent = `${failed}.${kept}`;
    return;
  }
  const count = hurt.size === 1 ? ` That is restart ${used} of ${allowance} for part ${[...hurt][0] + 1}.` : "";
  tissue.says.textContent = `${failed}. The supervisor started ${named(lost)} again.${kept}${count}`;
};

const hear = (now) => {
  const words = slide.events();
  const order = [0, 0, 0];
  for (let at = 0; at < words.length; at += 5) {
    const [what, nth, cell, first, second] = words.subarray(at, at + 5);
    const tissue = tissues[nth];
    const { wound, stage } = tissue;
    if (what === RAISED) {
      wound.renewed = first > 0;
    } else if (what === BORN) {
      stage[cell] = 0;
      tissue.shown[cell] = 0;
      tissue.born[cell] = now;
      if (wound.hurt.has(cell)) wound.used = second;
    } else if (what === GREW) {
      stage[cell] = first;
    } else if (what === HURT) {
      if (tissue.whole) tissue.wound = { hurt: new Set(), lost: new Set(), used: 0, renewed: false };
      tissue.whole = false;
      tissue.wound.hurt.add(cell);
      tissue.struck.add(cell);
    } else if (what === STOPPED) {
      const hurt = tissue.struck.delete(cell);
      wound.lost.add(cell);
      if (tissue.parts[cell]) {
        tissue.ghosts.push({ part: tissue.parts[cell], i: cell, hurt, from: now + order[nth] * APART });
        order[nth] += 1;
      }
      stage[cell] = null;
      tissue.shown[cell] = null;
    }
    if (what !== GREW && what !== FALLEN) tissue.stale = true;
  }
  for (const tissue of tissues) {
    if (!tissue.stale) continue;
    tissue.stale = false;
    tissue.whole = tissue.stage.every((stage) => stage !== null);
    tell(tissue);
  }
};

const draw = (tissue, now, passed) => {
  const { c, canvas, look, stage, shown } = tissue;
  for (let i = 0; i < PARTS; i += 1) {
    if (stage[i] === null) continue;
    const to = stage[i] / GROWN;
    shown[i] = still.matches ? to : shown[i] + (to - shown[i]) * (1 - Math.exp(-passed * 7));
  }
  const scale = canvas.width / 200;
  c.setTransform(1, 0, 0, 1, 0, 0);
  c.clearRect(0, 0, canvas.width, canvas.height);
  c.setTransform(scale, 0, 0, scale, canvas.width / 2, canvas.height / 2);
  tissue.fill ??= c.createPattern(texture, "repeat");
  tissue.fill.setTransform(new DOMMatrix().scale(0.42));
  tissue.parts = look.parts(shown, now, still.matches);
  look.under(c, tissue.parts, now);
  tissue.parts.forEach((part, i) => {
    if (part) drawPart(c, look, part, i, { over: tissue.over === i, grown: shown[i], texture: tissue.fill });
  });
  look.over?.(c, tissue.parts);
  tissue.ghosts = tissue.ghosts.filter((ghost) => drawGhost(c, look, ghost, Math.max(0, now - ghost.from), still.matches));
  c.font = `600 9px "Brygada 1918", serif`;
  c.textAlign = "center";
  c.textBaseline = "middle";
  c.fillStyle = look.ink;
  tissue.parts.forEach((part, i) => {
    if (!part) return;
    // On a stump the numbers would lie on top of each other.
    c.globalAlpha = part.clear ?? 1;
    c.fillText(`${i + 1}`, ...part.label);
  });
  c.globalAlpha = 1;
  tissue.keys.forEach((key, i) => {
    const age = stage[i] === null ? "gone" : `${Math.floor(now - tissue.born[i])}`;
    const seconds = key.lastChild;
    if (seconds.textContent !== age) seconds.textContent = age;
    key.classList.toggle("gone", stage[i] === null);
    key.classList.toggle("young", stage[i] !== null && stage[i] < GROWN);
  });
};

let last = performance.now() / 1000;
const frame = (at) => {
  const now = at / 1000;
  const passed = Math.min(0.1, Math.max(0, now - last));
  last = now;
  hear(now);
  tissues.forEach((tissue) => draw(tissue, now, passed));
  requestAnimationFrame(frame);
};
requestAnimationFrame(frame);
