import init, { Slide } from "./pkg/regrowth.js";
import { arbor } from "./arbor.js";
import { FLASHES, scope } from "./scope.js";

const GROWN = 4;
const [BORN, GREW, HURT, STOPPED, GAVE_UP] = [0, 1, 2, 3, 4];
// How long a severed piece takes to break up, in seconds. Its actors stop
// within milliseconds. The page lets that take longer.
const BREAK = 2.6;
const FLASH = 0.7;
// The most and the least that a pixel of the page shows of the field.
const AREA = 1.6e6;
const FINEST = 0.75;
// The most pixels to draw. Light this soft gains nothing from more.
const MOST = 2560 * 1440;

const still = matchMedia("(prefers-reduced-motion: reduce)");
const figure = new Intl.NumberFormat("en");
const get = (id) => document.getElementById(id);

const start = async () => {
  await init();
  await document.fonts.ready;
  const canvas = get("nerve");
  const [across, down] = [innerWidth, innerHeight];
  const unit = Math.max(FINEST, Math.sqrt((across * down) / AREA));
  const [wide, high] = [across / unit, down / unit];
  // No fibre grows where there is something to read, or around it.
  const texts = [...document.querySelectorAll(".quiet")].map((it) => it.getBoundingClientRect());
  const free = (x, y) => !texts.some((it) => x * unit < it.right + 30 && y * unit > it.top - 30);
  const tissue = arbor(wide, high, free);
  const { cells, bodies, fibres } = tissue;
  const total = cells.length;
  const paint = scope(canvas, tissue);
  if (!paint) throw new Error("This page draws with WebGL 2, which this browser doesn't offer.");
  canvas.addEventListener("webglcontextlost", (event) => event.preventDefault());
  canvas.addEventListener("webglcontextrestored", () => location.reload());
  const slide = Slide.nerve(new Uint32Array(fibres.segments), new Uint32Array(fibres.branches));
  get("count").textContent = figure.format(total);

  // What the actors said: the stage of each segment, or -1.
  const stage = new Int8Array(total).fill(-1);
  const { states } = paint;
  const fell = new Float64Array(total).fill(-1);
  const struck = new Uint8Array(total);
  const cutAt = new Float64Array(total).fill(-9);
  const unhurt = () => ({ cuts: 0, lost: 0, gaveUp: 0, touched: new Set() });
  let [wound, whole, flashes] = [unhurt(), 0, []];

  // Where the last segment is that lives from each one. They come in order.
  const until = new Int32Array(total);
  for (let n = total - 1; n >= 0; n -= 1) {
    until[n] = Math.max(until[n], n);
    const { before } = cells[n];
    if (before >= 0) until[before] = Math.max(until[before], until[n]);
  }

  const size = 14;
  const grid = new Map();
  cells.forEach(({ x, y, x0, y0 }, n) => {
    const key = Math.floor((x + x0) / 2 / size) * 4096 + Math.floor((y + y0) / 2 / size);
    if (!grid.has(key)) grid.set(key, []);
    grid.get(key).push(n);
  });
  const find = (x, y, reach) => {
    let [best, near] = [-1, reach];
    const [i, j] = [Math.floor(x / size), Math.floor(y / size)];
    for (let a = -1; a <= 1; a += 1) for (let b = -1; b <= 1; b += 1) for (const n of grid.get((i + a) * 4096 + j + b) ?? []) {
      if (stage[n] < 1) continue;
      const it = cells[n];
      // Those in focus come first.
      const far = Math.hypot((it.x + it.x0) / 2 - x, (it.y + it.y0) / 2 - y) + Math.abs(it.depth) * 5;
      if (far < near) [best, near] = [n, far];
    }
    return best;
  };
  let view = [wide / 2, high / 2, Math.min(wide, high) / 2];
  const place = (event) => {
    const short = Math.min(innerWidth, innerHeight);
    const each = (2 * view[2]) / short;
    return [view[0] + (event.clientX - innerWidth / 2) * each, view[1] + (event.clientY - innerHeight / 2) * each];
  };
  const seconds = () => performance.now() / 1000;
  let [last, over] = [null, -1];
  const cut = (x, y, reach) => {
    const n = find(x, y, reach);
    // Nothing is left to cut beyond a cut.
    if (n < 0) return;
    slide.poke(n);
    stage[n] = 0;
  };
  canvas.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    canvas.setPointerCapture(event.pointerId);
    last = place(event);
    flashes.push({ x: last[0], y: last[1], at: seconds(), size: 8 });
    cut(...last, event.pointerType === "touch" ? 20 : 13);
  });
  canvas.addEventListener("pointermove", (event) => {
    const [x, y] = place(event);
    if (event.pointerType !== "touch") over = last ? -1 : find(x, y, 13);
    if (!last) return;
    // Every fibre on the way, however fast the pointer went.
    const steps = Math.ceil(Math.hypot(x - last[0], y - last[1]) / 3);
    for (let n = 1; n <= steps; n += 1) cut(last[0] + ((x - last[0]) * n) / steps, last[1] + ((y - last[1]) * n) / steps, 5.5);
    last = [x, y];
  });
  for (const name of ["pointerup", "pointercancel"]) canvas.addEventListener(name, () => (last = null));
  canvas.addEventListener("pointerleave", () => (over = -1));
  get("one").addEventListener("click", () => {
    const good = cells.flatMap((it, n) => (stage[n] === GROWN && it.depth < 0.5 && until[n] - n > 60 && until[n] - n < total / 8 ? [n] : []));
    if (good.length > 0) slide.poke(good[Math.floor(Math.random() * good.length)]);
  });

  const tell = () => {
    const { cuts, lost, gaveUp, touched } = wound;
    if (cuts === 0) return;
    const beyond = figure.format(Math.max(0, touched.size - cuts));
    const parts = [cuts === 1 ? `You cut one segment, and ${beyond} beyond it stopped.` : `You cut ${figure.format(cuts)} segments, and ${beyond} beyond them stopped.`];
    if (gaveUp > 0) parts.push("One place failed too often, so its supervisor was replaced with the whole stretch.");
    parts.push(whole < total ? `${figure.format(Math.max(0, touched.size - (total - whole)))} of ${figure.format(touched.size)} have grown back.` : `All have grown back. The other ${figure.format(total - touched.size)} never stopped.`);
    const says = parts.join(" ");
    if (get("says").textContent !== says) get("says").textContent = says;
    if (whole === total && lost > 0 && get("heard").textContent !== says) get("heard").textContent = says;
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
        const { x, y, x0, y0 } = cells[n];
        flashes.push({ x: (x + x0) / 2, y: (y + y0) / 2, at: now, size: 17 });
      } else if (what === STOPPED) {
        // One that had only just started has nothing to show.
        if (states[n * 4] > 0.2) {
          fell[n] = struck[n] ? now : now + Math.random() * 0.25;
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

  const draw = (now, passed) => {
    const quick = still.matches ? 1 : 1 - Math.exp(-passed * 9);
    const slow = 1 - Math.exp(-passed * 8);
    for (let n = 0; n < total; n += 1) {
      const k = n * 4;
      states[k] += (Math.max(0, stage[n]) / GROWN - states[k]) * quick;
      if (fell[n] >= 0) {
        const gone = (now - fell[n]) / BREAK;
        states[k + 1] = gone >= 1 ? 0 : Math.max(0.001, gone);
        if (gone >= 1) fell[n] = -1;
      }
      states[k + 2] = Math.max(0, 1 - (now - cutAt[n]) / 0.6) ** 2;
      const want = over >= 0 && n >= over && n <= until[over] ? 1 : 0;
      states[k + 3] += (want - states[k + 3]) * slow;
    }
    canvas.classList.toggle("over", over >= 0);
    flashes = flashes.filter((it) => now - it.at < FLASH).slice(-FLASHES);
    flashes.forEach((it, n) => paint.sparks.set([it.x, it.y, (now - it.at) / FLASH, it.size], n * 4));
    paint.draw({ time: still.matches ? 0 : now % 3600, focus: 0, view, sparks: flashes.length });
  };

  const fit = () => {
    const ratio = Math.min(devicePixelRatio, Math.sqrt(MOST / (innerWidth * innerHeight)));
    canvas.width = Math.round(innerWidth * ratio);
    canvas.height = Math.round(innerHeight * ratio);
    // All of the field stays in sight, however the window changes.
    const short = Math.min(innerWidth, innerHeight);
    view = [wide / 2, high / 2, Math.max((wide * short) / innerWidth, (high * short) / innerHeight) / 2];
  };
  addEventListener("resize", fit);
  fit();

  let before = seconds();
  const frame = (at) => {
    const now = at / 1000;
    const passed = Math.min(0.1, Math.max(0, now - before));
    before = now;
    hear(now);
    draw(now, passed);
    requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
};

start().catch((error) => {
  get("trouble").textContent = `The nerve can't be shown. ${error.message ?? error}`;
});
