import init, { Slide } from "./pkg/regrowth.js";
import { arbor } from "./arbor.js";
import * as cysts from "./cysts.js";
import { fibres } from "./fibres.js";
import * as gut from "./gut.js";
import { FLASHES, microscope } from "./microscope.js";

const GROWN = 4;
const [BORN, GREW, HURT, STOPPED, GAVE_UP] = [0, 1, 2, 3, 4];
const FLASH = 0.7;
// The most and the least that a pixel of the page shows of the field.
const AREA = 1.6e6;
const FINEST = 0.75;
// The most pixels to draw. Light this soft gains nothing from more.
const MOST = 2560 * 1440;
// Frames further apart than this are late, in seconds. At worst it draws this
// part of the pixels in each direction.
const LATE = 0.021;
const COARSEST = 0.6;

const still = matchMedia("(prefers-reduced-motion: reduce)");
const figure = new Intl.NumberFormat("en");
const get = (id) => document.getElementById(id);

/** Tells whoever embeds the page what happens. Served alone, nobody listens. */
const announce = (what, more) => dispatchEvent(new CustomEvent("demo", { detail: { what, ...more } }));

const several = (count, one, many) => (count === 1 ? one : many(figure.format(count)));

// What differs between the tissues. `takes` in a shape tells the first and
// the last cell that stop when one is hurt. `fall` is how long one takes to
// fall apart, in seconds, and `apart` how long after the first of them
// another may begin to. Their actors stop within milliseconds.
const TISSUES = {
  "one-for-one": {
    shape: gut.shape,
    paint: gut.paint,
    start: ({ sizes }) => Slide.gut(new Uint32Array(sizes)),
    fall: 1.5,
    apart: 0,
    near: [15, 7],
    good: () => true,
    says: (cuts) => several(cuts, "You hurt one cell, and no other stopped.", (n) => `You hurt ${n} cells, and no other stopped.`),
    did: "One cell",
    whole: "the whole ring",
  },
  "one-for-all": {
    shape: cysts.shape,
    paint: cysts.paint,
    start: ({ sizes }) => Slide.testis(new Uint32Array(sizes)),
    fall: 1.7,
    apart: 0.3,
    near: [15, 8],
    good: () => true,
    says: (cuts, others) => several(cuts, `You hurt one cell, and the ${others} joined to it stopped too.`, (n) => `You hurt ${n} cells, and ${others} joined to them stopped too.`),
    did: "One cell",
    whole: "the whole group",
  },
  "rest-for-one": {
    shape: arbor,
    paint: fibres,
    start: ({ fibres: { segments, branches } }) => Slide.nerve(new Uint32Array(segments), new Uint32Array(branches)),
    fall: 2.6,
    apart: 0.25,
    near: [13, 5.5],
    good: (beyond, total) => beyond > Math.min(60, total / 20) && beyond < total / 5,
    says: (cuts, others) => several(cuts, `You cut one segment, and ${others} beyond it stopped.`, (n) => `You cut ${n} segments, and ${others} beyond them stopped.`),
    did: "One segment",
    whole: "all its segments",
  },
};

const seconds = () => performance.now() / 1000;
const unhurt = () => ({ cuts: 0, lost: 0, gaveUp: 0, touched: new Set() });

/** Starts a tissue, with its text and its place under the microscope. */
const culture = (name, scope, [wide, high], free) => {
  const kind = TISSUES[name];
  const text = document.querySelector(`[data-tissue="${name}"]`);
  const shape = kind.shape(wide, high, free);
  const { cells, takes } = shape;
  const total = cells.length;
  const layers = kind.paint(scope, shape);
  const slide = kind.start(shape);
  text.querySelector(".count").textContent = figure.format(total);
  const says = text.querySelector(".says");

  // What the actors said: the stage of each cell, or -1.
  const stage = new Int8Array(total).fill(-1);
  const { states } = layers.film;
  const fell = new Float64Array(total).fill(-1);
  const struck = new Uint8Array(total);
  const cutAt = new Float64Array(total).fill(-9);
  let [wound, whole] = [unhurt(), 0];
  const flashes = [];

  const size = 16;
  const grid = new Map();
  cells.forEach(({ x, y }, n) => {
    const key = Math.floor(x / size) * 4096 + Math.floor(y / size);
    if (!grid.has(key)) grid.set(key, []);
    grid.get(key).push(n);
  });
  const find = (x, y, reach) => {
    let [best, near] = [-1, reach];
    const [i, j] = [Math.floor(x / size), Math.floor(y / size)];
    for (let a = -1; a <= 1; a += 1) for (let b = -1; b <= 1; b += 1) for (const n of grid.get((i + a) * 4096 + j + b) ?? []) {
      if (stage[n] < 1) continue;
      // Those in focus come first.
      const far = Math.hypot(cells[n].x - x, cells[n].y - y) + Math.abs(cells[n].depth) * 5;
      if (far < near) [best, near] = [n, far];
    }
    return best;
  };
  const hurt = (x, y, reach) => {
    const n = find(x, y, reach);
    if (n < 0) return;
    slide.poke(n);
    stage[n] = 0;
    announce("used");
  };
  /** Hurts the cell here, and tells whether there is one. */
  const click = (x, y, coarse) => {
    flashes.push({ x, y, at: seconds(), size: 8 });
    hurt(x, y, kind.near[0] * (coarse ? 1.5 : 1));
  };
  /** Hurts every cell on the way, however fast the pointer went. */
  const drag = ([x0, y0], [x, y]) => {
    const steps = Math.ceil(Math.hypot(x - x0, y - y0) / 3);
    for (let n = 1; n <= steps; n += 1) hurt(x0 + ((x - x0) * n) / steps, y0 + ((y - y0) * n) / steps, kind.near[1]);
  };
  const point = (x, y) => find(x, y, kind.near[0]);
  const somewhere = () => {
    const good = cells.flatMap((it, n) => {
      const [first, last] = takes(n);
      return stage[n] === GROWN && it.depth < 0.5 && it.x > 0 && it.x < wide && it.y > 0 && it.y < high && kind.good(last - first, total) ? [n] : [];
    });
    if (good.length === 0) return;
    slide.poke(good[Math.floor(Math.random() * good.length)]);
    announce("used");
  };

  const tell = () => {
    const { cuts, lost, gaveUp, touched } = wound;
    if (cuts === 0) return;
    const parts = gaveUp > 0
      ? [`${kind.did} failed too often, so its supervisor was replaced with ${kind.whole}.`]
      : [kind.says(cuts, figure.format(Math.max(0, touched.size - cuts)))];
    const rest = figure.format(total - touched.size);
    if (whole < total) parts.push(touched.size === 1 ? "It is growing back." : `${figure.format(Math.max(0, touched.size - (total - whole)))} of ${figure.format(touched.size)} have grown back.`);
    else parts.push(touched.size === 1 ? `It has grown back.` : `All have grown back. The other ${rest} never stopped.`);
    const all = parts.join(" ");
    if (says.textContent !== all) says.textContent = all;
    if (whole === total && lost > 0 && get("heard").textContent !== all) get("heard").textContent = all;
  };

  const hear = (now) => {
    const words = slide.events();
    if (words.length === 0) return;
    for (let at = 0; at < words.length; at += 3) {
      const [what, n, more] = [words[at], words[at + 1], words[at + 2]];
      if (what === BORN) {
        stage[n] = 0;
        states[n * 4] = 0;
      } else if (what === GREW) {
        stage[n] = more;
      } else if (what === HURT) {
        if (whole === total) wound = unhurt();
        wound.cuts += 1;
        struck[n] = 1;
        cutAt[n] = now;
        flashes.push({ x: cells[n].x, y: cells[n].y, at: now, size: 17 });
      } else if (what === STOPPED) {
        // One that had only just started has nothing to show.
        if (states[n * 4] > 0.2) {
          fell[n] = struck[n] ? now : now + Math.random() * kind.apart;
          states[n * 4 + 1] = 0;
        }
        states[n * 4] = 0;
        struck[n] = 0;
        stage[n] = -1;
        wound.lost += 1;
        wound.touched.add(n);
      } else if (what === GAVE_UP) {
        wound.gaveUp += 1;
      }
    }
    whole = stage.reduce((sum, it) => sum + (it === GROWN ? 1 : 0), 0);
    tell();
  };

  /** Draws it, with what the pointer is on lit up. */
  const draw = (now, passed, over, view) => {
    const [first, last] = over < 0 ? [0, -1] : takes(over);
    const quick = still.matches ? 1 : 1 - Math.exp(-passed * 9);
    const slow = 1 - Math.exp(-passed * 8);
    for (let n = 0; n < total; n += 1) {
      const k = n * 4;
      states[k] += (Math.max(0, stage[n]) / GROWN - states[k]) * quick;
      if (fell[n] >= 0) {
        const gone = (now - fell[n]) / kind.fall;
        states[k + 1] = gone >= 1 ? 0 : Math.max(0.001, gone);
        if (gone >= 1) fell[n] = -1;
      }
      states[k + 2] = Math.max(0, 1 - (now - cutAt[n]) / 0.6) ** 2;
      const want = n >= first && n <= last ? 1 : 0;
      states[k + 3] += (want - states[k + 3]) * slow;
    }
    while (flashes.length > 0 && (now - flashes[0].at > FLASH || flashes.length > FLASHES)) flashes.shift();
    flashes.forEach((it, n) => scope.sparks.set([it.x, it.y, Math.max(0, (now - it.at) / FLASH), it.size], n * 4));
    scope.draw(layers, { time: still.matches ? 0 : now % 3600, focus: 0, view, sparks: flashes.length });
  };
  return { name, total, hear, draw, click, drag, point, somewhere };
};

const start = async () => {
  await init();
  await document.fonts.ready;
  const canvas = get("field");
  const scope = microscope(canvas);
  if (!scope) throw new Error("This page draws with WebGL 2, which this browser doesn't offer.");
  canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
  canvas.addEventListener("webglcontextrestored", () => location.reload());
  const unit = Math.max(FINEST, Math.sqrt((innerWidth * innerHeight) / AREA));
  const field = [innerWidth / unit, innerHeight / unit];

  // Each tissue starts when it is first looked at, and lives on after that.
  const cultures = new Map();
  let [seen, last, over] = [null, null, -1];
  const look = () => {
    const name = Object.hasOwn(TISSUES, location.hash.slice(1)) ? location.hash.slice(1) : Object.keys(TISSUES)[0];
    for (const it of document.querySelectorAll("nav a")) it.toggleAttribute("aria-current", it.hash === `#${name}`);
    for (const it of document.querySelectorAll("[data-tissue]")) it.hidden = it.dataset.tissue !== name;
    [last, over] = [null, -1];
    if (!cultures.has(name)) {
      // Nothing grows where there is something to read, or around it.
      const text = document.querySelector("main").getBoundingClientRect();
      cultures.set(name, culture(name, scope, field, (x, y) => x * unit > text.right + 45 || y * unit < text.top - 45));
    }
    seen = cultures.get(name);
  };
  look();
  addEventListener("hashchange", () => {
    look();
    announce("tissue", { strategy: seen.name });
  });

  let view = [0, 0, 1];
  let detail = 1;
  const fit = () => {
    const ratio = Math.min(devicePixelRatio, Math.sqrt(MOST / (innerWidth * innerHeight))) * detail;
    canvas.width = Math.round(innerWidth * ratio);
    canvas.height = Math.round(innerHeight * ratio);
    // All of the field stays in sight, however the window changes.
    const short = Math.min(innerWidth, innerHeight);
    view = [field[0] / 2, field[1] / 2, Math.max((field[0] * short) / innerWidth, (field[1] * short) / innerHeight) / 2];
  };
  addEventListener("resize", fit);
  fit();

  const place = (event) => {
    const each = (2 * view[2]) / Math.min(innerWidth, innerHeight);
    return [view[0] + (event.clientX - innerWidth / 2) * each, view[1] + (event.clientY - innerHeight / 2) * each];
  };
  canvas.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    canvas.setPointerCapture(event.pointerId);
    last = place(event);
    seen.click(...last, event.pointerType === "touch");
  });
  canvas.addEventListener("pointermove", (event) => {
    const here = place(event);
    if (event.pointerType !== "touch") over = last ? -1 : seen.point(...here);
    if (!last) return;
    seen.drag(last, here);
    last = here;
  });
  for (const name of ["pointerup", "pointercancel"]) canvas.addEventListener(name, () => (last = null));
  canvas.addEventListener("pointerleave", () => (over = -1));
  for (const button of document.querySelectorAll("main button")) button.addEventListener("click", () => seen.somewhere());

  // When many frames come late, it draws fewer pixels until they don't. After
  // a while in time it tries more again, and waits longer each time that was
  // too much.
  let [frames, late, steady, wait] = [0, 0, 0, 10];
  const pace = (took) => {
    if (took > 0.2) return;
    [frames, late] = [frames + 1, late + (took > LATE ? 1 : 0)];
    if (frames < 40) return;
    const slow = late > frames / 8;
    [frames, late, steady] = [0, 0, slow ? 0 : steady + 1];
    const next = slow ? Math.max(COARSEST, detail * 0.88) : steady >= wait ? Math.min(1, detail / 0.88) : detail;
    if (next === detail) return;
    if (next > detail) [steady, wait] = [0, wait * 2];
    detail = next;
    fit();
  };

  let before = seconds();
  const frame = (at) => {
    const now = at / 1000;
    pace(now - before);
    const passed = Math.min(0.1, Math.max(0, now - before));
    before = now;
    for (const it of cultures.values()) it.hear(now);
    canvas.classList.toggle("over", over >= 0);
    seen.draw(now, passed, over, view);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
  announce("started", { actors: seen.total, strategy: seen.name });
};

start().catch((error) => {
  const reason = error.message ?? error;
  get("trouble").textContent = `The tissue can't be shown. ${reason}`;
  announce("failed", { reason });
});
