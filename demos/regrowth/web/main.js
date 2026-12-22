import init, { Slide } from "./pkg/regrowth.js";
import { HIGH, WIDE, layout } from "./layout.js";
import { stain } from "./stain.js";

const GROWN = 4;
const [BORN, GREW, HURT, STOPPED, GAVE_UP] = [0, 1, 2, 3, 4];
// How long a cell takes to fall apart. A group stops within milliseconds.
// The page shows that in the order it happened, but spread out: this long
// between two cells of a group, or of the arm, which has far more of them.
const FALL = 0.7;
const APART = 0.02;
const APART_IN_ARM = 0.0005;
// How near the pointer must come to a cell, in the units of the layout.
const NEAR = 6;

const still = matchMedia("(prefers-reduced-motion: reduce)");
const figure = new Intl.NumberFormat("en");
const cells = (count) => `${figure.format(count)} ${count === 1 ? "cell" : "cells"}`;

const unhurt = () => ({ hurt: 0, lost: 0, back: 0, gaveUp: 0, touched: new Set() });

const start = async () => {
  await init();
  const fields = layout();
  const [gut, testis, arm] = fields;
  const slide = new Slide(new Uint32Array(gut.sizes), new Uint32Array(testis.sizes), arm.sizes[0], new Uint32Array(arm.sizes.slice(1)), 16, 3);
  document.getElementById("limit").textContent =
    `A supervisor replaces the same cell ${slide.allowance} times within ${slide.span === 60 ? "a minute" : `${slide.span} seconds`}. If it fails once more, the supervisor gives up and is started again itself, with its whole group.`;
  document.getElementById("count").textContent = figure.format(fields.reduce((sum, it) => sum + it.cells.length, 0));

  const heard = document.getElementById("heard");
  const tissues = fields.map((field, nth) => {
    const section = document.querySelector(`[data-tissue="${nth}"]`);
    const canvas = section.querySelector("canvas");
    const count = field.cells.length;
    const paint = stain(canvas, field);
    // The graphics card can take everything back, for instance after sleep.
    canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
    canvas.addEventListener("webglcontextrestored", () => location.reload());
    const tissue = {
      ...field,
      count,
      canvas,
      paint,
      name: section.querySelector("h2").textContent,
      alive: section.querySelector(".alive"),
      says: section.querySelector(".says"),
      // What the actors said: the stage of each cell, or -1.
      stage: new Int8Array(count).fill(-1),
      living: 0,
      // When each cell began to fall apart, for the page.
      fell: new Float64Array(count).fill(-1),
      struck: new Uint8Array(count),
      over: -1,
      wound: unhurt(),
      // When the last cell of each group began to fall apart.
      latest: new Map(),
      // Which cells are near a point.
      grid: new Map(),
    };
    field.cells.forEach(({ at }, i) => {
      const key = `${Math.floor(at[0] / 12)},${Math.floor(at[1] / 12)}`;
      tissue.grid.set(key, [...(tissue.grid.get(key) ?? []), i]);
    });
    const find = (x, y) => {
      let [best, near] = [-1, NEAR];
      const [i, j] = [Math.floor(x / 12), Math.floor(y / 12)];
      for (let a = -1; a <= 1; a += 1) for (let b = -1; b <= 1; b += 1) for (const n of tissue.grid.get(`${i + a},${j + b}`) ?? []) {
        const [u, v] = field.cells[n].at;
        const far = Math.hypot(u - x, v - y);
        if (far < near && tissue.stage[n] >= 0) [best, near] = [n, far];
      }
      return best;
    };
    const place = (event) => {
      const box = canvas.getBoundingClientRect();
      return [((event.clientX - box.left) / box.width) * WIDE, ((event.clientY - box.top) / box.height) * HIGH];
    };
    let last = null;
    const cut = new Set();
    const hurt = (x, y) => {
      const n = find(x, y);
      if (n < 0 || cut.has(n)) return;
      cut.add(n);
      slide.poke(field.first + n);
    };
    canvas.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      canvas.setPointerCapture(event.pointerId);
      last = place(event);
      cut.clear();
      hurt(...last);
    });
    canvas.addEventListener("pointermove", (event) => {
      const [x, y] = place(event);
      tissue.over = find(x, y);
      if (last === null) return;
      // Every cell on the way, however fast the pointer went.
      const steps = Math.ceil(Math.hypot(x - last[0], y - last[1]) / 3);
      for (let n = 1; n <= steps; n += 1) hurt(last[0] + ((x - last[0]) * n) / steps, last[1] + ((y - last[1]) * n) / steps);
      last = [x, y];
    });
    for (const name of ["pointerup", "pointercancel"]) canvas.addEventListener(name, () => (last = null));
    canvas.addEventListener("pointerleave", () => (tissue.over = -1));
    new ResizeObserver(([{ contentRect }]) => {
      canvas.width = Math.round(contentRect.width * devicePixelRatio);
      canvas.height = Math.round(contentRect.height * devicePixelRatio);
    }).observe(canvas);
    return tissue;
  });
  if (tissues.some((it) => !it.paint)) throw new Error("This page draws with WebGL 2, which this browser doesn't offer.");

  document.getElementById("one").addEventListener("click", () => {
    for (const it of tissues) {
      // Somewhere in the middle of the arm, where there's something to lose.
      const [top, bottom] = it === tissues[2] ? [0.35, 0.6] : [0.1, 0.9];
      const seen = it.cells.flatMap(({ at: [x, y] }, n) => (x > 20 && x < WIDE - 20 && y > top * HIGH && y < bottom * HIGH ? [n] : []));
      slide.poke(it.first + seen[Math.floor(Math.random() * seen.length)]);
    }
  });

  const tissueOf = (cell) => tissues.findLast((it) => cell >= it.first);

  const tell = (it) => {
    const { hurt, lost, back, gaveUp } = it.wound;
    it.alive.textContent = it.living === it.count ? `${cells(it.count)} alive` : `${figure.format(it.living)} of ${cells(it.count)} alive`;
    if (hurt === 0) return;
    const taken = lost - hurt;
    const parts = [`You hurt ${figure.format(hurt)}.`];
    if (taken > 0) parts.push(`The supervisors stopped ${figure.format(taken)} more.`);
    if (gaveUp > 0) parts.push("One of them gave up on a cell and was replaced with its whole group.");
    const spared = it.count - it.wound.touched.size;
    const rest = spared > 0 ? `, and ${figure.format(spared)} never stopped.` : ".";
    if (back < lost) parts.push(`${figure.format(back)} of ${figure.format(lost)} back so far.`);
    else parts.push(lost === 1 ? `It's back${rest}` : `All ${figure.format(lost)} are back${rest}`);
    it.says.textContent = parts.join(" ");
    // Read out only what it came to, not every step.
    if (it.living === it.count) heard.textContent = `${it.name}: ${it.says.textContent}`;
  };

  const hear = (now) => {
    const words = slide.events();
    for (let at = 0; at < words.length; at += 3) {
      const [what, cell, more] = [words[at], words[at + 1], words[at + 2]];
      const it = tissueOf(cell);
      const n = cell - it.first;
      it.stale = true;
      if (what === BORN) {
        it.stage[n] = 0;
        it.living += 1;
        if (it.wound.touched.has(n)) it.wound.back += 1;
        it.paint.states[n * 4] = 0;
      } else if (what === GREW) {
        it.stage[n] = more;
      } else if (what === HURT) {
        if (it.living === it.count) it.wound = unhurt();
        it.wound.hurt += 1;
        it.struck[n] = 1;
      } else if (what === STOPPED) {
        it.stage[n] = -1;
        it.living -= 1;
        it.wound.lost += 1;
        it.wound.touched.add(n);
        if (it.struck[n]) {
          it.fell[n] = now;
        } else {
          const whole = it === tissues[2];
          const group = whole ? 0 : it.starts.findLastIndex((from) => cell >= from);
          it.fell[n] = Math.max(now + 0.12, (it.latest.get(group) ?? 0) + (whole ? APART_IN_ARM : APART));
          it.latest.set(group, it.fell[n]);
        }
      } else if (what === GAVE_UP) {
        it.wound.gaveUp += 1;
      }
    }
    for (const it of tissues) if (it.stale) {
      it.stale = false;
      tell(it);
    }
  };

  const draw = (it, now, passed) => {
    const { states } = it.paint;
    const quick = still.matches ? 1 : 1 - Math.exp(-passed * (it === tissues[2] ? 14 : 6));
    for (let n = 0; n < it.count; n += 1) {
      const k = n * 4;
      if (it.fell[n] >= 0) {
        // It goes on falling apart until it's gone, or until there is a new
        // one in its place.
        const gone = (now - it.fell[n]) / FALL;
        if (gone >= 1) {
          it.fell[n] = -1;
          it.struck[n] = 0;
        }
        states[k + 1] = Math.max(0.001, Math.min(1, gone));
        states[k + 2] = it.struck[n];
        if (gone < 1) continue;
      }
      if (it.stage[n] < 0) {
        states[k] = 0;
        states[k + 1] = 1;
        states[k + 2] = 0;
        continue;
      }
      states[k] += (it.stage[n] / GROWN - states[k]) * quick;
      states[k + 1] = 0;
      states[k + 3] = n === it.over ? 1 : 0;
    }
    it.canvas.classList.toggle("over", it.over >= 0);
    it.paint.draw(still.matches ? 0 : now);
  };

  let last = performance.now() / 1000;
  const frame = (at) => {
    const now = at / 1000;
    const passed = Math.min(0.1, Math.max(0, now - last));
    last = now;
    hear(now);
    for (const it of tissues) draw(it, now, passed);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
};

start().catch((error) => {
  document.getElementById("trouble").textContent = `The tissues can't be shown. ${error.message ?? error}`;
});
