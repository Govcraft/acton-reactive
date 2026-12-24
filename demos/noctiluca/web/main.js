// Draws a sea of actors and passes on how the visitor stirs it.
//
// The sea goes on in beats. A speck sets out on a course and keeps to it
// until the water takes it another way, and it hears of that at the start of
// a beat. A course says where it began, the speed, and how that changes, so
// the graphics card can work out where a speck is at any moment, exactly as
// the actor itself does.

const MOST = 1000000;
/** How often a speck hears how the water flows, in times a second. */
const BEATS = Math.min(16, Math.max(1, Number(new URLSearchParams(location.search).get("beats")) || 8));
/** How long a beat lasts, in milliseconds. */
const BEAT = Math.round(1000 / BEATS);
/** How many beats to have ready before they are drawn: a quarter of a second's worth. */
const AHEAD = Math.max(1, Math.round(250 / BEAT));
// If a beat comes late the sea has to wait for it. From then on it keeps one
// more in hand, up to so many, and answers the pointer a little later.
const MOST_AHEAD = AHEAD + 2;
/** How many specks one worker looks after at most. */
const SPECKS_A_WORKER = 84000;
const SPECKS_A_GIGABYTE = 125000;
const SPECKS_IN_HAND = 60000;
const WORKERS = 12;
/** How much of the speed of a hand the water takes up. */
const GRIP = 1;
/** The highest speed it takes up, in heights of the sea a second. */
const RUSH = 2.5;
/** How far from the pointer it does, in heights. */
const REACH = 0.03;
/** Bytes that tell a speck's course. */
const COURSE = 16;

const $ = (id) => document.getElementById(id);
const canvas = $("sea");
const notice = $("notice");
const slider = $("specks");
const whole = new Intl.NumberFormat("en-US");

/** Tells whoever embeds the page what happens. Served alone, nobody listens. */
const announce = (what, more) => dispatchEvent(new CustomEvent("demo", { detail: { what, ...more } }));

function explain(problem) {
  notice.hidden = false;
  notice.textContent = problem;
  announce("failed", { reason: problem });
}

/** The cores that neither the page nor the water needs. */
const spareCores = () => Math.min(WORKERS, Math.max(1, (navigator.hardwareConcurrency || 4) - 3));
const fitting = () => Math.min(matchMedia("(pointer: coarse)").matches ? SPECKS_IN_HAND : MOST, spareCores() * SPECKS_A_WORKER, (navigator.deviceMemory || 8) * SPECKS_A_GIGABYTE);

// ---- Drawing ----

// The light of all the specks is added up first, the dim and the flashing
// apart. The water around spreads that light, which gives every flash its
// halo. Then each of the sums gets its colour.

/** How much of its glow a speck keeps over a second. The same as in speck.rs. */
const AFTERGLOW = 0.42;
/** How much of the light goes on to each wider halo. */
const SPREAD = 0.85;

const SPECK_VERTEX = `#version 300 es
precision highp float;
layout(location = 0) in vec2 a_from;
layout(location = 1) in vec4 a_speeds;
layout(location = 2) in vec2 a_last;
// The beat, and which part of it is over.
uniform vec2 u_now;
uniform float u_ratio;
uniform float u_size;
uniform float u_light;
out vec2 v_light;
void main() {
  // How long ago the speck set out on its course.
  float after = (mod(u_now.x - round(a_last.y * 65535.0), 65536.0) + u_now.y) * ${BEAT / 1000};
  // Speeds come as 0..1 for -2..2, and their changes for -16..16.
  vec4 speeds = (a_speeds * (65535.0 / 32767.0) - 1.0) * vec4(2.0, 2.0, 16.0, 16.0);
  vec2 pace = speeds.xy + speeds.zw * after;
  vec2 at = fract(a_from + (speeds.xy + pace) * 0.5 * after);
  gl_Position = vec4(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
  gl_PointSize = u_size;
  pace.x *= u_ratio;
  // Fast water looks a little lighter than calm water. The flash fades by
  // the same rule as AFTERGLOW in speck.rs.
  v_light = u_light * vec2(0.55 + min(4.0 * dot(pace, pace), 0.9), a_last.x * exp(after * ${Math.log(AFTERGLOW)}));
}`;
const SPECK_FRAGMENT = `#version 300 es
precision mediump float;
in vec2 v_light;
out vec4 light;
void main() { light = vec4(v_light, 0.0, 1.0); }`;
const SHEET_VERTEX = `#version 300 es
void main() { gl_Position = vec4(vec2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2.0 - 1.0, 0.0, 1.0); }`;
const SHEET_FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D u_light;
uniform sampler2D u_halo;
uniform vec2 u_whole;
out vec4 color;
void main() {
  vec2 sum = texelFetch(u_light, ivec2(gl_FragCoord.xy), 0).rg;
  vec2 halo = texture(u_halo, gl_FragCoord.xy / u_whole).rg;
  vec3 light = sum.r * vec3(0.004, 0.030, 0.085) + sum.g * vec3(0.030, 0.42, 1.10);
  // Water swallows red first and blue last.
  light += halo.r * vec3(0.000, 0.0015, 0.006) + halo.g * vec3(0.002, 0.085, 0.30);
  // Strong light turns white, as it does on film and in the eye.
  light += max(0.0, light.b - 1.6) * vec3(0.30, 0.25, 0.0);
  color = vec4(pow(1.0 - exp(-light), vec3(1.0 / 2.2)), 1.0);
  // A little noise hides the steps between dark shades.
  float grain = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  color.rgb += (grain - 0.5) / 255.0 * step(0.002, light.b);
}`;
// Reads a picture softly at another size.
const HALO_FRAGMENT = `#version 300 es
precision highp float;
uniform sampler2D u_light;
uniform vec2 u_whole;
uniform float u_much;
out vec4 light;
void main() {
  vec2 at = gl_FragCoord.xy / u_whole;
  vec2 one = 1.0 / vec2(textureSize(u_light, 0));
  vec2 sum = texture(u_light, at + one).rg + texture(u_light, at - one).rg
    + texture(u_light, at + vec2(one.x, -one.y)).rg + texture(u_light, at + vec2(-one.x, one.y)).rg;
  light = vec4(sum * 0.25 * u_much, 0.0, 1.0);
}`;

const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, powerPreference: "high-performance" });

function program(vertex, fragment) {
  const made = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    gl.attachShader(made, shader);
  }
  gl.linkProgram(made);
  const names = Array.from({ length: gl.getProgramParameter(made, gl.ACTIVE_UNIFORMS) }, (_, nth) => gl.getActiveUniform(made, nth).name);
  return { made, at: Object.fromEntries(names.map((name) => [name, gl.getUniformLocation(made, name)])) };
}

let drawSpecks;
let drawSheet;
let drawHalo;
let sheet = null;
/** The halo at a quarter of the size, and then at half of that each time. */
let halos = [];

/** A picture that light can be added up in. */
function layer(wide, high) {
  const [texture, frame] = [gl.createTexture(), gl.createFramebuffer()];
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RG16F, wide, high, 0, gl.RG, gl.HALF_FLOAT, null);
  for (const side of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, side, gl.CLAMP_TO_EDGE);
  for (const way of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, way, gl.LINEAR);
  gl.bindFramebuffer(gl.FRAMEBUFFER, frame);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  return { texture, frame, wide, high };
}

function resize() {
  const ratio = Math.min(2, devicePixelRatio || 1);
  const [wide, high] = [canvas.clientWidth, canvas.clientHeight].map((side) => Math.max(1, Math.round(side * ratio)));
  if (canvas.width === wide && canvas.height === high && sheet) return;
  canvas.width = wide;
  canvas.height = high;
  for (const { texture, frame } of [sheet, ...halos].filter(Boolean)) {
    gl.deleteTexture(texture);
    gl.deleteFramebuffer(frame);
  }
  sheet = layer(wide, high);
  halos = [];
  // The widest halo is as wide on every screen.
  for (let part = 4; part === 4 || high / part > 24; part *= 2) halos.push(layer(Math.ceil(wide / part), Math.ceil(high / part)));
}

/** Draws one picture softly into another. */
function soften(from, to, much) {
  gl.bindFramebuffer(gl.FRAMEBUFFER, to.frame);
  gl.viewport(0, 0, to.wide, to.high);
  gl.bindTexture(gl.TEXTURE_2D, from.texture);
  gl.uniform2f(drawHalo.at.u_whole, to.wide, to.high);
  gl.uniform1f(drawHalo.at.u_much, much);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
}

/** Lets the light spread through the water: ever wider, and then all of it together. */
function glow() {
  gl.useProgram(drawHalo.made);
  halos.forEach((halo, nth) => soften(halos[nth - 1] ?? sheet, halo, 1));
  gl.enable(gl.BLEND);
  for (let nth = halos.length - 1; nth > 0; nth -= 1) soften(halos[nth], halos[nth - 1], SPREAD);
  gl.disable(gl.BLEND);
}

/** What the graphics card keeps of one worker's specks: one buffer for each beat that may be drawn. */
function shelf(specks) {
  return Array.from({ length: MOST_AHEAD + 2 }, () => {
    const [array, buffer] = [gl.createVertexArray(), gl.createBuffer()];
    gl.bindVertexArray(array);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, specks * COURSE, gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.UNSIGNED_SHORT, true, COURSE, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 4, gl.UNSIGNED_SHORT, true, COURSE, 4);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.UNSIGNED_SHORT, true, COURSE, 12);
    return { array, buffer, beat: -1 };
  });
}

// ---- The sea ----

let sea = null;
let module;

function drain(old) {
  old.spring.terminate();
  for (const shoal of old.shoals) {
    shoal.worker.terminate();
    for (const { array, buffer } of shoal.shelf) {
      gl.deleteVertexArray(array);
      gl.deleteBuffer(buffer);
    }
  }
}

function fill() {
  if (sea) drain(sea);
  notice.hidden = false;
  notice.textContent = "Starting the actors.";
  $("note").hidden = true;
  const specks = Number(slider.value);
  const ratio = canvas.clientWidth / canvas.clientHeight;
  // Twice as many points along the longer side, unless the sea is about square.
  const [across, down] = ratio > 1.4 ? [512, 256] : ratio < 0.7 ? [256, 512] : [256, 256];
  const seed = crypto.getRandomValues(new Uint32Array(1))[0];
  const count = Math.min(spareCores(), Math.ceil(specks / SPECKS_A_WORKER) || 1);
  const start = () => new Worker(new URL("worker.js", import.meta.url), { type: "module" });
  const now = { specks, ratio, shoals: [], asked: 0, ahead: AHEAD, late: false, time: 0, last: null, pushes: [], sum: 0, begun: null };
  const trouble = ({ data, message }) => (data?.trouble || message) && explain(`The sea has stopped: ${data?.trouble ?? message}`);
  const ports = [];
  for (let nth = 0; nth < count; nth += 1) {
    const mine = Math.floor((specks * (nth + 1)) / count) - Math.floor((specks * nth) / count);
    const { port1, port2 } = new MessageChannel();
    ports.push(port1);
    const shoal = { worker: start(), specks: mine, shelf: shelf(mine), newest: -1, ready: false, handled: 0, memory: 0 };
    shoal.worker.postMessage({ module, ports: [port2], shoal: [mine, (seed + nth * 7919) >>> 0, across, down, ratio, BEAT] }, [port2]);
    shoal.worker.onerror = trouble;
    shoal.worker.onmessage = (event) => {
      const { data } = event;
      trouble(event);
      shoal.ready ||= Boolean(data.ready);
      shoal.memory = data.memory ?? shoal.memory;
      if (!data.courses || sea !== now) return;
      const place = shoal.shelf[data.beat % shoal.shelf.length];
      gl.bindBuffer(gl.ARRAY_BUFFER, place.buffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, data.courses);
      place.beat = data.beat;
      shoal.newest = data.beat;
      timed(now, data);
      now.sum += (data.handled - shoal.handled) >>> 0;
      shoal.handled = data.handled;
    };
    now.shoals.push(shoal);
  }
  now.spring = start();
  now.spring.onerror = trouble;
  now.spring.onmessage = trouble;
  now.spring.postMessage({ module, ports, spring: [across, down, ratio, seed, BEAT] }, ports);
  sea = now;
}

/** Asks the water for as many beats as should be ready. */
function ask() {
  const wanted = Math.floor((sea.time * 1000) / BEAT) + sea.ahead;
  while (sea.asked <= wanted) {
    sea.spring.postMessage({ pushes: new Float32Array(sea.pushes.splice(0).flat()) });
    sea.asked += 1;
  }
}

function draw(now) {
  requestAnimationFrame(draw);
  if (!sea || !sea.shoals.every((shoal) => shoal.ready)) return;
  ask();
  const newest = Math.min(...sea.shoals.map((shoal) => shoal.newest));
  if (newest < 0) return;
  if (sea.last === null) {
    sea.begun = now;
    notice.hidden = true;
    $("note").hidden = false;
    announce("started", { actors: sea.specks, workers: sea.shoals.length + 1 });
  } else {
    // If the actors fall behind, the sea slows down with them.
    const until = ((newest + 1) * BEAT) / 1000 - 1e-4;
    const next = sea.time + Math.min(0.1, (now - sea.last) / 1000);
    if (STATS) {
      stats.gaps.push(now - sea.last);
      if (next > until) stats.held += 1;
    }
    const late = next > until;
    // The first seconds are rough, and say little about the rest.
    if (late && !sea.late && sea.time > 3) sea.ahead = Math.min(MOST_AHEAD, sea.ahead + 1);
    sea.late = late;
    sea.time = Math.min(until, next);
  }
  sea.last = now;
  const beat = Math.floor((sea.time * 1000) / BEAT);
  resize();
  gl.bindFramebuffer(gl.FRAMEBUFFER, sheet.frame);
  gl.viewport(0, 0, canvas.width, canvas.height);
  gl.clearColor(0, 0, 0, 1);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  gl.useProgram(drawSpecks.made);
  const size = Math.max(1, Math.round(canvas.height / 1100));
  gl.uniform2f(drawSpecks.at.u_now, beat % 65536, (sea.time * 1000) / BEAT - beat);
  gl.uniform1f(drawSpecks.at.u_ratio, sea.ratio);
  gl.uniform1f(drawSpecks.at.u_size, size);
  // As bright as a whole, however many there are and however large the page.
  gl.uniform1f(drawSpecks.at.u_light, Math.min(3, (1.6 * canvas.width * canvas.height) / (sea.specks * size * size)));
  for (const shoal of sea.shoals) {
    const place = shoal.shelf[beat % shoal.shelf.length];
    if (place.beat !== beat) continue;
    gl.bindVertexArray(place.array);
    gl.drawArrays(gl.POINTS, 0, shoal.specks);
  }
  gl.bindVertexArray(null);
  gl.disable(gl.BLEND);
  glow();
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  gl.viewport(0, 0, canvas.width, canvas.height);
  gl.useProgram(drawSheet.made);
  gl.uniform2f(drawSheet.at.u_whole, canvas.width, canvas.height);
  gl.uniform1i(drawSheet.at.u_halo, 1);
  gl.activeTexture(gl.TEXTURE1);
  gl.bindTexture(gl.TEXTURE_2D, halos[0].texture);
  gl.activeTexture(gl.TEXTURE0);
  gl.bindTexture(gl.TEXTURE_2D, sheet.texture);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
}

// ---- How long each part takes, for ?stats ----

const STATS = new URLSearchParams(location.search).has("stats");
const stats = { beats: new Map(), done: [], gaps: [], held: 0, log: [] };

/** Notes when each part of a beat was over, once the last worker is done with it. */
function timed(now, { beat, times }) {
  if (!STATS) return;
  const all = stats.beats.get(beat) ?? [];
  all.push([...times, performance.timeOrigin + performance.now()]);
  stats.beats.set(beat, all);
  if (all.length < now.shoals.length) return;
  stats.beats.delete(beat);
  const last = (nth) => Math.max(...all.map((one) => one[nth]));
  const works = all.map((one) => one[3] - one[2]);
  stats.done.push({
    water: all[0][1] - all[0][0],
    "wait for a worker": Math.max(...all.map((one) => one[2] - one[1])),
    "specks, slowest worker": Math.max(...works),
    "specks, middle worker": works.sort((a, b) => a - b)[works.length >> 1],
    "way to the page": Math.max(...all.map((one) => one[4] - one[3])),
    "whole beat": last(4) - all[0][0],
  });
}

function sayStats() {
  const share = (list, part) => Math.round(list.sort((a, b) => a - b)[Math.floor(list.length * part)] ?? 0);
  const line = { at: Math.round(sea?.time ?? 0), frames: Math.round(stats.gaps.length / 10), held: stats.held, hand: sea?.ahead };
  for (const part of Object.keys(stats.done[0] ?? {})) {
    const list = stats.done.map((one) => one[part]);
    line[part] = [0.5, 0.9, 0.99].map((much) => share(list, much)).join(" / ");
  }
  stats.log.push(line);
  Object.assign(stats, { done: [], gaps: [], held: 0 });
  let board = $("stats");
  if (!board) {
    board = document.body.appendChild(document.createElement("pre"));
    board.id = "stats";
  }
  const heads = Object.keys(line);
  const rows = [heads, ...stats.log.slice(-18).map((one) => heads.map((head) => String(one[head] ?? "")))];
  const wide = heads.map((_, nth) => Math.max(...rows.map((row) => row[nth].length)));
  board.textContent = `Milliseconds: middle / slowest tenth / slowest hundredth. A beat takes ${BEAT}, and 'hand' says how many are kept in hand.\n${rows.map((row) => row.map((cell, nth) => cell.padStart(wide[nth])).join("  ")).join("\n")}`;
}
if (STATS) setInterval(sayStats, 10000);

let told = null;
function tell() {
  if (!sea?.begun) return;
  const now = performance.now();
  const seconds = Math.floor((now - sea.begun) / 1000);
  if (told?.sea === sea) $("rate").textContent = whole.format(Math.round((sea.sum - told.sum) / (now - told.now)) * 1000);
  told = { sea, now, sum: sea.sum };
  $("adrift").textContent = whole.format(sea.specks + sea.shoals.length + 1);
  $("sum").textContent = whole.format(sea.sum);
  $("while").textContent = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

// ---- The visitor ----

const hands = new Map();
/** How far the hands have gone, in heights of the sea. */
let stirred = 0;
canvas.addEventListener("pointermove", (event) => {
  const box = canvas.getBoundingClientRect();
  const at = [(event.clientX - box.left) / box.width, (event.clientY - box.top) / box.height];
  const was = hands.get(event.pointerId);
  hands.set(event.pointerId, { at, when: event.timeStamp });
  if (!was || !sea) return;
  const seconds = (event.timeStamp - was.when) / 1000;
  const moved = [(at[0] - was.at[0]) * sea.ratio, at[1] - was.at[1]];
  const far = Math.hypot(...moved);
  if (!far || seconds <= 0 || seconds > 0.2) return;
  // A pointer that only crosses the sea isn't stirring it yet.
  if (stirred < 1 && stirred + far >= 1) announce("used");
  stirred += far;
  // A hand drags the water along on the whole way it takes. The pushes
  // overlap, so each gets its share.
  const steps = Math.ceil(far / REACH);
  const share = Math.min(RUSH, (GRIP * far) / seconds) / far / REACH / 1.8;
  const push = moved.map((way) => (way * share * far) / steps);
  for (let step = 0.5; step < steps; step += 1) {
    const part = step / steps;
    sea.pushes.push([was.at[0] + (at[0] - was.at[0]) * part, was.at[1] + (at[1] - was.at[1]) * part, ...push, REACH]);
  }
});
for (const gone of ["pointerleave", "pointercancel"]) canvas.addEventListener(gone, (event) => hands.delete(event.pointerId));
slider.addEventListener("input", () => ($("specks-out").textContent = whole.format(slider.value)));
slider.addEventListener("change", fill);

try {
  if (!gl) throw new Error("This page needs WebGL 2.");
  if (!gl.getExtension("EXT_color_buffer_float") && !gl.getExtension("EXT_color_buffer_half_float")) throw new Error("This graphics card cannot add up light.");
  gl.getExtension("EXT_float_blend");
  drawSpecks = program(SPECK_VERTEX, SPECK_FRAGMENT);
  drawSheet = program(SHEET_VERTEX, SHEET_FRAGMENT);
  drawHalo = program(SHEET_VERTEX, HALO_FRAGMENT);
  slider.value = fitting();
  $("specks-out").textContent = whole.format(slider.value);
  module = await WebAssembly.compileStreaming(fetch(new URL("pkg/noctiluca_bg.wasm", import.meta.url)));
  resize();
  fill();
  window.sea = () => sea;
  window.stats = stats;
  setInterval(tell, 1000);
  requestAnimationFrame(draw);
} catch (error) {
  explain(error.message);
}
