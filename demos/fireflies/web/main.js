// Draws the meadow and carries the pointer to the actors. Every decision
// about when a firefly flashes or restarts is made in WebAssembly, by the
// actors themselves. This file only paints what they report.

import init, { Field } from "./pkg/fireflies.js";

const SPECIES = ["#ffb84d", "#c9f05a", "#8fd3ff"];
const STRATEGY = ["one for one", "one for all", "rest for one"];
const COLONY_SIDE = 4;
const FLASH_MS = 1300;
const BIRTH_MS = 600;

const $ = (id) => document.getElementById(id);
const canvas = $("lights");
const marks = $("marks");
const notice = $("notice");
const whole = new Intl.NumberFormat("en-US");
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

/**
 * Picks a grid that fills the meadow with a few thousand fireflies. The
 * colonies come in a multiple of three across, so the bands are equal.
 */
function chooseGrid(width, height) {
  const wanted = Math.min(4800, Math.max(400, (width * height) / 300));
  const cell = Math.min(28, Math.max(15, Math.sqrt((width * height) / wanted)));
  const across = Math.max(3, Math.round(width / cell / COLONY_SIDE / 3) * 3);
  const cols = across * COLONY_SIDE;
  const down = Math.max(1, Math.floor(height / (width / cols) / COLONY_SIDE));
  return { cols, rows: down * COLONY_SIDE };
}

// Every firefly is one point. The shader gives it a resting dot, a glow as
// bright as its flash and, if its own timer set it off, a white centre.
const VERTEX = `
attribute vec2 home;
attribute float band;
attribute vec2 state;
uniform vec2 view;
uniform float cell;
uniform float ratio;
uniform float widest;
varying vec3 colour;
varying float light;
varying float hot;
varying float radius;
void main() {
  light = state.x;
  hot = state.y;
  colour = band < 0.5 ? vec3(1.0, 0.722, 0.302) : band < 1.5 ? vec3(0.788, 0.941, 0.353) : vec3(0.561, 0.827, 1.0);
  float reach = min(widest, cell * ratio * (1.7 + 2.3 * max(light, 0.0)));
  radius = reach / (2.0 * ratio);
  vec2 clip = home / view * 2.0 - 1.0;
  gl_Position = light < 0.0 ? vec4(2.0, 2.0, 0.0, 1.0) : vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = reach;
}`;

const FRAGMENT = `
precision mediump float;
uniform float dot;
varying vec3 colour;
varying float light;
varying float hot;
varying float radius;
void main() {
  float d = length(gl_PointCoord - 0.5) * 2.0;
  float halo = (0.85 * exp(-d * d * 8.5) + 0.35 * exp(-d * d * 90.0)) * (1.0 - d);
  float body = 0.34 * (1.0 - smoothstep(dot - 0.6, dot + 0.6, d * radius));
  float centre = hot * light * exp(-d * d * 170.0);
  float glow = max(light * max(halo, 0.0), body);
  gl_FragColor = vec4(colour * glow + vec3(1.0, 0.98, 0.92) * centre, min(1.0, glow + centre));
}`;

/** Compiles the two shaders, or says why the meadow cannot be drawn. */
function painter(gl) {
  const program = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program));
  gl.useProgram(program);
  return program;
}

/** How bright a flash is `age` milliseconds after it began. */
function brightness(age) {
  const rise = calm ? 160 : 45;
  return age < rise ? age / rise : Math.exp(-(age - rise) / (calm ? 520 : 340));
}

/** A repeatable offset in -0.5..0.5 so the meadow is not a lattice. */
function scatter(cell, salt) {
  let h = Math.imul(cell + 1, 0x9e3779b1) ^ Math.imul(salt + 7, 0x85ebca6b);
  h = Math.imul(h ^ (h >>> 15), 0x2c1b3c6d);
  h ^= h >>> 12;
  return ((h >>> 0) / 4294967296) - 0.5;
}

function ordinal(n) {
  const tail = n % 100;
  const suffix = tail > 10 && tail < 14 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th";
  return `${n}${suffix}`;
}

function explain(problem) {
  notice.hidden = false;
  notice.classList.add("trouble");
  notice.textContent = problem;
}

async function open() {
  if (location.protocol === "file:") {
    explain("A browser will not load WebAssembly from a file. Run “make fireflies” in the repository and open the address it prints.");
    return;
  }
  try {
    await init();
  } catch (error) {
    explain(`The actor runtime did not load: ${error.message}. Run “make fireflies” to build it, then reload.`);
    return;
  }

  const gl = canvas.getContext("webgl", { antialias: false });
  if (!gl) {
    explain("The meadow is drawn with WebGL, which this browser has switched off. Turn on hardware acceleration and reload.");
    return;
  }

  // The text below the meadow takes its final height once the type is in.
  await document.fonts.ready;
  const meadow = $("meadow");
  const { cols, rows } = chooseGrid(canvas.clientWidth, canvas.clientHeight);
  const cells = cols * rows;
  const seed = crypto.getRandomValues(new Uint32Array(1))[0];
  const field = new Field(cols, rows, COLONY_SIDE, seed);
  const [colonies, second, third] = field.layout();
  const bandOf = (cell) => {
    const col = cell % cols;
    return col < second ? 0 : col < third ? 1 : 2;
  };

  // What the actors have reported so far.
  const alive = new Uint8Array(cells);
  const lives = new Uint32Array(cells);
  const flashedAt = new Float64Array(cells).fill(-1e9);
  const led = new Uint8Array(cells);
  const bornAt = new Float64Array(cells).fill(-1e9);
  let living = 0;
  let restarts = 0;
  let lastBirth = -1e9;
  let planted = false;

  // Where each firefly sits, in units of one cell.
  const homeX = new Float32Array(cells);
  const homeY = new Float32Array(cells);
  for (let cell = 0; cell < cells; cell += 1) {
    homeX[cell] = (cell % cols) + 0.5 + scatter(cell, 1) * 0.56;
    homeY[cell] = Math.floor(cell / cols) + 0.5 + scatter(cell, 2) * 0.56;
  }

  // The lights are drawn with WebGL, in one call for the whole meadow.
  let program;
  try {
    program = painter(gl);
  } catch (error) {
    explain(`This browser could not prepare the drawing of the meadow: ${error.message}`);
    return;
  }
  const uniform = (name) => gl.getUniformLocation(program, name);
  const attribute = (name, width, buffer) => {
    const at = gl.getAttribLocation(program, name);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.enableVertexAttribArray(at);
    gl.vertexAttribPointer(at, width, gl.FLOAT, false, 0, 0);
  };
  const homes = new Float32Array(cells * 2);
  const states = new Float32Array(cells * 2).fill(-1);
  const [homeBuffer, bandBuffer, stateBuffer] = [gl.createBuffer(), gl.createBuffer(), gl.createBuffer()];
  attribute("band", 1, bandBuffer);
  gl.bufferData(gl.ARRAY_BUFFER, Float32Array.from({ length: cells }, (_, cell) => bandOf(cell)), gl.STATIC_DRAW);
  attribute("home", 2, homeBuffer);
  attribute("state", 2, stateBuffer);
  gl.bufferData(gl.ARRAY_BUFFER, states, gl.DYNAMIC_DRAW);
  gl.uniform1f(uniform("widest"), gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE)[1]);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  gl.clearColor(0, 0, 0, 0);

  const pen = marks.getContext("2d");
  let marked = false;
  let size = 0;
  let left = 0;
  let top = 0;
  let ratio = 1;

  function fit() {
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    ratio = Math.min(2, devicePixelRatio || 1);
    canvas.width = marks.width = Math.round(width * ratio);
    canvas.height = marks.height = Math.round(height * ratio);
    size = Math.min(width / cols, height / rows);
    left = (width - cols * size) / 2;
    top = (height - rows * size) / 2;
    marked = true;

    for (let cell = 0; cell < cells; cell += 1) {
      homes[cell * 2] = left + homeX[cell] * size;
      homes[cell * 2 + 1] = top + homeY[cell] * size;
    }
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.bindBuffer(gl.ARRAY_BUFFER, homeBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, homes, gl.STATIC_DRAW);
    gl.uniform2f(uniform("view"), width, height);
    gl.uniform1f(uniform("cell"), size);
    gl.uniform1f(uniform("ratio"), ratio);
    gl.uniform1f(uniform("dot"), Math.max(1.1, size * 0.07));

    // Each caption is exactly as wide as the band of meadow it describes.
    const care = $("care").style;
    care.setProperty("--bands-left", `${left}px`);
    care.setProperty("--bands-width", `${cols * size}px`);
    care.setProperty("--band-1", `${second * size}px`);
    care.setProperty("--band-2", `${(third - second) * size}px`);
    care.setProperty("--band-3", `${(cols - third) * size}px`);
  }

  /** Takes in everything the actors reported since the last call. */
  function listen(now) {
    for (const word of field.sightings()) {
      const kind = word >>> 28;
      const cell = word & 0x0fffffff;
      if (kind === 5) {
        planted = true;
      } else if (cell >= cells) {
        continue;
      } else if (kind === 1) {
        living += alive[cell] ? 0 : 1;
        alive[cell] = 1;
        restarts += lives[cell] > 0 ? 1 : 0;
        lastBirth = lives[cell] > 0 ? now : lastBirth;
        lives[cell] += 1;
        bornAt[cell] = now;
      } else if (kind === 2) {
        living -= alive[cell] ? 1 : 0;
        alive[cell] = 0;
      } else {
        flashedAt[cell] = now;
        led[cell] = kind === 3 ? 1 : 0;
      }
    }
  }

  // The pointer.
  let hovered = -1;
  let kin = [];
  let pressed = false;
  let pointerX = 0;
  let pointerY = 0;

  function cellAt(event) {
    const box = canvas.getBoundingClientRect();
    pointerX = event.clientX - box.left;
    pointerY = event.clientY - box.top;
    const col = Math.floor((pointerX - left) / size);
    const row = Math.floor((pointerY - top) / size);
    return col >= 0 && col < cols && row >= 0 && row < rows ? row * cols + col : -1;
  }

  function hover(cell) {
    if (cell === hovered) return;
    hovered = cell;
    kin = cell < 0 ? [] : Array.from(field.kin(cell));
    if (cell < 0) $("label").hidden = true;
    else field.inspect(cell);
  }

  function act(cell, event, sweep) {
    if (cell < 0) return;
    if (event.shiftKey) field.spark(cell);
    else field.swat(cell % cols, Math.floor(cell / cols), sweep ? 1 : 0);
  }

  canvas.addEventListener("pointermove", (event) => {
    const cell = cellAt(event);
    const moved = cell !== hovered;
    hover(cell);
    if (pressed && moved) act(cell, event, true);
  });
  canvas.addEventListener("pointerdown", (event) => {
    pressed = true;
    canvas.setPointerCapture(event.pointerId);
    const cell = cellAt(event);
    hover(cell);
    act(cell, event, false);
  });
  let fading = 0;
  const release = (event) => {
    pressed = false;
    // A finger never leaves the way a mouse does, so its label times out.
    clearTimeout(fading);
    if (event.pointerType !== "mouse") fading = setTimeout(() => hover(-1), 2600);
  };
  canvas.addEventListener("pointerup", release);
  canvas.addEventListener("pointercancel", release);
  canvas.addEventListener("pointerleave", () => {
    if (!pressed) hover(-1);
  });

  /** Fills in the specimen label from a firefly's own reply. */
  function describe(portrait) {
    if (portrait.cell !== hovered) return;
    $("label-name").textContent = `firefly-${portrait.cell}`;
    $("label-life").textContent = `${ordinal(portrait.life + 1)} life in this cell. Colony ${portrait.colony} restarts ${STRATEGY[bandOf(portrait.cell)]}.`;
    $("label-flashes").textContent = `${whole.format(portrait.flashes)} flashes, ${whole.format(portrait.led)} of them on its own timer.`;
    $("label-hears").textContent = `Tells ${portrait.neighbours} neighbours each time.`;
    $("label-ern").textContent = `This label is its reply to a message. It answers as ${portrait.name}`;
    const label = $("label");
    label.hidden = false;
    const x = pointerX + 18 + label.offsetWidth > meadow.clientWidth ? pointerX - 18 - label.offsetWidth : pointerX + 18;
    const y = Math.min(pointerY + 14, meadow.clientHeight - label.offsetHeight - 8);
    label.style.left = `${Math.max(8, x)}px`;
    label.style.top = `${Math.max(8, y)}px`;
  }

  /** Draws the rings: swatted fireflies, new arrivals and hovered kin. */
  function mark(now) {
    const busy = kin.length > 0 || living < cells || now - lastBirth < BIRTH_MS;
    if (!busy && !marked) return;
    pen.setTransform(ratio, 0, 0, ratio, 0, 0);
    pen.clearRect(0, 0, marks.width, marks.height);
    marked = busy;
    if (!busy) return;

    // An empty ring marks a swatted firefly until its supervisor starts a
    // new one, which arrives as a ring closing on its dot.
    pen.lineWidth = 1.25;
    pen.strokeStyle = "#efe7d2";
    for (let cell = 0; cell < cells; cell += 1) {
      if (lives[cell] === 0) continue;
      const fresh = lives[cell] > 1 && now - bornAt[cell] < BIRTH_MS;
      if (alive[cell] && !fresh) continue;
      const grown = alive[cell] ? (now - bornAt[cell]) / BIRTH_MS : 0;
      pen.globalAlpha = alive[cell] ? 0.9 * (1 - grown) : 0.6;
      pen.beginPath();
      pen.arc(homes[cell * 2], homes[cell * 2 + 1], size * (0.3 - 0.2 * grown), 0, Math.PI * 2);
      pen.stroke();
    }

    // Hovering shows which fireflies would restart together.
    pen.lineWidth = 1;
    for (const cell of kin) {
      pen.globalAlpha = cell === hovered ? 1 : 0.6;
      pen.strokeStyle = SPECIES[bandOf(cell)];
      pen.beginPath();
      pen.arc(homes[cell * 2], homes[cell * 2 + 1], size * 0.42, 0, Math.PI * 2);
      pen.stroke();
    }
  }

  function frame(now) {
    listen(now);
    const portrait = field.portrait();
    if (portrait) describe(portrait);

    for (let cell = 0; cell < cells; cell += 1) {
      const age = now - flashedAt[cell];
      // A newborn flares white for a moment, so a restart is easy to spot.
      const flare = lives[cell] > 1 ? Math.max(0, 1 - (now - bornAt[cell]) / BIRTH_MS) : 0;
      const flash = age < FLASH_MS ? brightness(age) : 0;
      states[cell * 2] = alive[cell] ? Math.max(flash, flare * 0.8) : -1;
      states[cell * 2 + 1] = flare > 0 ? 1 : led[cell];
    }
    gl.bindBuffer(gl.ARRAY_BUFFER, stateBuffer);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, states);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.POINTS, 0, cells);

    mark(now);
    requestAnimationFrame(frame);
  }

  // The dials.
  const dials = ["period", "reaction", "rest", "drift"].map($);
  const spoken = {
    period: (v) => `${(v / 1000).toFixed(1)} s`,
    reaction: (v) => `${v} ms`,
    rest: (v) => `${v}% of it`,
    drift: (v) => `${v}%`,
  };
  const show = () => {
    for (const dial of dials) $(`${dial.id}-out`).textContent = spoken[dial.id](Number(dial.value));
  };
  $("dials").addEventListener("input", () => {
    show();
    field.retune(...dials.map((dial) => Number(dial.value)));
  });
  $("swat-all").addEventListener("click", () => field.swat_all());
  show();

  // The running count, in words.
  let handledBefore = field.handled();
  let countedAt = performance.now();
  let rate = 0;
  function count() {
    const now = performance.now();
    listen(now);
    const handled = field.handled();
    const fresh = ((handled - handledBefore) >>> 0) / ((now - countedAt) / 1000);
    rate = rate === 0 ? fresh : rate * 0.6 + fresh * 0.4;
    handledBefore = handled;
    countedAt = now;

    const trouble = field.trouble();
    if (trouble) {
      explain(`The meadow stopped: ${trouble}. Reload the page to plant a new one.`);
      return;
    }
    if (!planted) {
      notice.textContent = `Starting ${whole.format(cells)} fireflies and ${whole.format(colonies)} supervisors. ${whole.format(living)} are up.`;
    } else if (!notice.classList.contains("trouble")) {
      notice.hidden = true;
      $("note").hidden = false;
      $("alive").textContent = whole.format(living);
      $("colonies").textContent = whole.format(colonies);
      $("rate").textContent = whole.format(Math.round(rate / 10) * 10);
      $("restarts").textContent = whole.format(restarts);
    }
    if (hovered >= 0) field.inspect(hovered);
  }

  fit();
  new ResizeObserver(fit).observe(canvas);
  // A hidden tab gets no frames, but the actors keep reporting.
  setInterval(count, 400);
  count();
  requestAnimationFrame(frame);
}

open();
