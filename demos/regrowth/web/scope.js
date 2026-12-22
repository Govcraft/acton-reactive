// The microscope. It draws fibres that glow in the dark, and only adds
// light, as a real one does: what is out of focus spreads the same light
// over a wider place.

const ACROSS = 128;
/** The most flashes at once. */
export const FLASHES = 48;

// The dyes, as light.
const DYES = [[0.05, 1, 0.3], [1, 0.07, 0.56], [0.05, 0.36, 1], [1, 0.42, 0.04], [0.5, 0.14, 1]];

const COMMON = `#version 300 es
precision highp float;
precision highp sampler2D;
float hash(float n) { return fract(sin(n * 127.1) * 43758.5453); }
float hash2(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash2(i), hash2(i + vec2(1, 0)), f.x), mix(hash2(i + vec2(0, 1)), hash2(i + vec2(1, 1)), f.x), f.y);
}
`;

// From a place in the field to the screen. The tissue moves a little, and
// what is nearer moves more.
const VIEW = `
uniform vec3 view; // the middle of the field, and half of what is seen of it
uniform vec2 shape;
uniform float time;
uniform float grain; // how large a pixel is in the field
uniform float focus;
vec4 seen(vec2 at, float depth) {
  vec2 sway = vec2(sin(time * 0.31 + at.y * 0.004 + depth), cos(time * 0.27 + at.x * 0.0035)) * (1.6 - depth * 0.9);
  vec2 p = (at + sway - view.xy) / (view.z * shape);
  return vec4(p.x, -p.y, 0, 1);
}
float soften(float depth) { return 0.35 + 9.5 * abs(depth - focus); }
`;

const FIBRE = [`${COMMON}${VIEW}
layout(location = 0) in vec2 at;
layout(location = 1) in vec2 side;
layout(location = 2) in vec4 of; // number, the one before, how far along it, -1 or 1
layout(location = 3) in vec4 look; // length so far, radius, depth, dye
uniform sampler2D states;
uniform vec3 dyes[5];
out vec2 inside; // along and across
flat out float number;
out vec4 state;
out float radius;
out float blur;
flat out vec3 dye;
vec4 get(float n) { int i = int(n); return texelFetch(states, ivec2(i % ${ACROSS}, i / ${ACROSS}), 0); }
void main() {
  vec4 own = get(of.x);
  vec4 before = of.y < 0.0 ? vec4(1, 0, own.z, own.w) : get(of.y);
  state = mix(before, own, of.z);
  // What fell apart did so on its own.
  state.y = own.y;
  number = of.x;
  radius = look.y;
  blur = soften(look.z);
  dye = dyes[int(look.w)];
  float reach = radius * 2.2 + blur * 2.4 + grain * 1.5 + (own.y > 0.0 ? 7.0 : 0.0);
  inside = vec2(look.x, of.w * reach);
  gl_Position = seen(at + side * of.w * reach, look.z);
}`, `${COMMON}
in vec2 inside;
flat in float number;
in vec4 state;
in float radius;
in float blur;
flat in vec3 dye;
uniform float grain;
out vec4 light;
void main() {
  float along = inside.x, across = inside.y;
  float grown = clamp(state.x, 0.0, 1.0);
  // Fibres swell here and there, where they hold more.
  float swell = noise(vec2(along * 0.085, dye.x * 7.0));
  swell = 0.72 + 1.5 * swell * swell * swell;
  float r = radius * mix(0.4, 1.0, grown) * swell;
  float wide = sqrt(r * r * 0.42 + blur * blur + grain * grain * 0.2);
  float shine = r / wide * exp(-0.5 * across * across / (wide * wide));
  // What moves about inside catches the light, where it is in focus.
  float speck = noise(vec2(along * 0.42, across * 0.5 + dye.y * 9.0));
  shine *= mix(1.0, 0.62 + 0.95 * speck, smoothstep(3.0, 0.5, blur));
  // A new end is thin and full of light.
  float tip = grown * (1.0 - grown) * 4.0;
  float there = smoothstep(0.0, 0.35, grown);
  vec3 c = dye * shine * (there * (0.62 + 0.5 * state.w) + 0.02);
  c += mix(dye, vec3(1), 0.45) * shine * tip * 2.6;

  // A fibre that lost its cell body breaks into beads, which drift apart
  // and are cleared away.
  float gone = state.y;
  if (gone > 0.0) {
    float whole = 1.0 - smoothstep(0.0, 0.28, gone);
    float old = radius * swell;
    float w = sqrt(old * old * 0.42 + blur * blur + grain * grain * 0.2);
    vec3 left = dye * 0.62 * old / w * exp(-0.5 * across * across / (w * w)) * whole;
    float beads = smoothstep(0.08, 0.34, gone);
    float space = 8.5;
    for (float k = -1.0; k <= 1.0; k += 1.0) {
      float n = floor(along / space) + k;
      float s = hash(n + dye.z * 31.0), u = hash(n * 1.7 + 5.0);
      vec2 middle = vec2((n + 0.2 + 0.6 * s) * space, (u - 0.5) * 11.0 * gone * gone);
      float size = radius * (0.75 + 0.9 * u) * (1.0 - 0.45 * gone);
      float spread = sqrt(size * size * 0.5 + blur * blur);
      vec2 off = vec2(along, across) - middle;
      float last = 0.55 + 0.45 * s;
      left += dye * 1.25 * size * size / (spread * spread) * exp(-0.5 * dot(off, off) / (spread * spread)) * beads * (1.0 - smoothstep(last * 0.45, last, gone));
    }
    c += left;
  }
  // Where it was cut, light pours out.
  c += (vec3(0.75, 0.8, 1.0) + dye) * state.z * shine * 3.0;
  light = vec4(c, 1);
}`];

// Out of focus a segment is a soft round spot. Many in a row make a smooth
// band without corners or ends.
const SPOT = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 of; // place, length, number
layout(location = 2) in vec3 look; // radius, depth, dye
uniform sampler2D states;
uniform vec3 dyes[5];
out vec2 inside;
flat out vec3 shine;
void main() {
  int i = int(of.w);
  vec4 state = texelFetch(states, ivec2(i % ${ACROSS}, i / ${ACROSS}), 0);
  float wide = sqrt(look.x * look.x * 0.42 + pow(soften(look.y), 2.0));
  float grown = clamp(state.x, 0.0, 1.0);
  float left = state.y > 0.0 ? 1.0 - smoothstep(0.0, 0.8, state.y) : 0.0;
  float much = smoothstep(0.0, 0.35, grown) * (0.62 + 0.5 * state.w) + 0.02 + grown * (1.0 - grown) * 3.0 + state.z * 2.0 + left * 0.6;
  shine = dyes[int(look.z)] * much * look.x / wide * of.z / (2.5066 * wide);
  inside = corner * 3.0;
  gl_Position = seen(of.xy + inside * wide, look.y);
}`, `${COMMON}
in vec2 inside;
flat in vec3 shine;
out vec4 light;
void main() { light = vec4(shine * exp(-0.5 * dot(inside, inside)), 1); }`];
/** From this depth on it is used. */
const BEHIND = 0.5;

const BODY = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 body; // place, radius, depth
layout(location = 2) in vec2 kind; // dye, how lively
uniform vec3 dyes[5];
out vec2 inside;
flat out vec4 of;
flat out vec3 dye;
void main() {
  float blur = soften(body.w);
  float reach = body.z * 1.5 + blur * 2.6;
  inside = corner * reach;
  of = vec4(body.z, blur, kind.y, kind.x + body.x);
  dye = dyes[int(kind.x)];
  gl_Position = seen(body.xy + corner * reach, body.w);
}`, `${COMMON}
in vec2 inside;
flat in vec4 of;
flat in vec3 dye;
out vec4 light;
void main() {
  float r = of.x, blur = of.y;
  float turn = atan(inside.y, inside.x);
  float edge = r * (1.0 + 0.07 * sin(turn * 2.0 + of.w) + 0.04 * sin(turn * 3.0 + of.w * 2.0));
  float d = length(inside);
  // A ball full of dye, but for its nucleus.
  float ball = sqrt(max(0.0, 1.0 - d * d / (edge * edge)));
  float soft = max(blur * 1.3, 0.8);
  float disc = 1.0 - smoothstep(edge - soft, edge + soft, d);
  float fill = mix(ball, 0.6, clamp(blur / r * 2.0, 0.0, 1.0)) * 0.75 + 0.35;
  vec2 heart = inside - r * vec2(0.16 * cos(of.w), 0.16 * sin(of.w));
  float core = 1.0 - smoothstep(r * 0.42 - soft, r * 0.42 + soft, length(heart));
  float speck = noise(inside * 0.55 + of.w) * 0.6 + noise(inside * 1.3) * 0.4;
  float shine = disc * fill * (0.62 + 0.75 * speck) * (1.0 - 0.62 * core);
  shine *= r / (r + blur);
  light = vec4((dye * 1.5 + vec3(0.12)) * shine * (1.0 + of.z), 1);
}`];

const FLASH = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 flash; // place, age, size
out vec2 inside;
flat out float age;
void main() {
  inside = corner * 3.0;
  age = flash.z;
  gl_Position = seen(flash.xy + corner * flash.w * 3.0, 0.0);
}`, `${COMMON}
in vec2 inside;
flat in float age;
out vec4 light;
void main() {
  float d = length(inside);
  float hit = exp(-d * d * mix(9.0, 1.2, sqrt(age))) * pow(1.0 - age, 3.0);
  float streak = exp(-abs(inside.y) * 26.0 - abs(inside.x) * 1.7) + exp(-abs(inside.x) * 26.0 - abs(inside.y) * 1.7);
  light = vec4(vec3(0.62, 0.7, 1.0) * (hit * 7.0 + streak * 2.2 * pow(1.0 - age, 7.0)), 1);
}`];

const SHEET = `#version 300 es
precision highp float;
out vec2 at;
void main() { vec2 p = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.0; at = p; gl_Position = vec4(p * 2.0 - 1.0, 0, 1); }`;

// Halves a picture, and spreads it as lenses and the tissue itself do.
const SHRINK = `#version 300 es
precision highp float;
in vec2 at; uniform sampler2D from; uniform vec2 step; out vec4 c;
void main() {
  c = texture(from, at) * 4.0;
  c += texture(from, at + step * vec2(-1, -1)) + texture(from, at + step * vec2(1, -1)) + texture(from, at + step * vec2(-1, 1)) + texture(from, at + step);
  c /= 8.0;
}`;
const WIDEN = `#version 300 es
precision highp float;
in vec2 at; uniform sampler2D from; uniform vec2 step; uniform float much; out vec4 c;
void main() {
  c = texture(from, at + step * vec2(-2, 0)) + texture(from, at + step * vec2(2, 0)) + texture(from, at + step * vec2(0, -2)) + texture(from, at + step * vec2(0, 2));
  c += 2.0 * (texture(from, at + step * vec2(-1, 1)) + texture(from, at + step) + texture(from, at + step * vec2(-1, -1)) + texture(from, at + step * vec2(1, -1)));
  c *= much / 12.0;
}`;
const SHOW = `${COMMON}
in vec2 at; uniform sampler2D from; uniform sampler2D haze; uniform float time; out vec4 colour;
void main() {
  vec3 c = texture(from, at).rgb + texture(haze, at).rgb * 0.5;
  // The brightest light runs over into the other colours.
  float most = max(c.r, max(c.g, c.b));
  c += vec3(1) * max(0.0, most - 1.0) * 0.35;
  c = 1.0 - exp(-c * 1.45);
  // Few photons come from the dark, so it is never quite even.
  float grit = hash2(gl_FragCoord.xy * 0.37 + fract(time) * 61.0) - 0.5;
  c += grit * 0.055 * sqrt(max(c, vec3(0)));
  colour = vec4(pow(max(c, vec3(0)), vec3(1.0 / 2.2)), 1);
}`;

const program = (gl, [vertex, fragment]) => {
  const made = gl.createProgram();
  for (const [type, text] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    gl.attachShader(made, shader);
  }
  gl.linkProgram(made);
  if (!gl.getProgramParameter(made, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(made));
  const places = new Map();
  const at = (name) => {
    if (!places.has(name)) places.set(name, gl.getUniformLocation(made, name));
    return places.get(name);
  };
  return { made, at };
};

/** Ribbons along the fibres. Neighbours share their edges, so that nothing
 * is drawn twice where they meet. */
const ribbons = ({ cells, bodies }) => {
  const FINE = 3;
  const points = [];
  const order = [];
  const follows = new Map();
  cells.forEach(({ before, stretch }, n) => {
    if (before >= 0 && cells[before].stretch === stretch) follows.set(before, n);
  });
  const until = cells.map((_, n) => (cells[n + 1]?.before === n ? n + 1 : n));
  const way = (n) => {
    const { x, y, x0, y0 } = cells[n];
    return [x - x0, y - y0];
  };
  const unit = ([x, y]) => {
    const long = Math.hypot(x, y) || 1;
    return [x / long, y / long];
  };
  cells.forEach((cell, n) => {
    if (cell.depth > BEHIND) return;
    const own = way(n);
    const last = cell.before >= 0 ? way(cell.before) : own;
    const next = follows.has(n) ? way(follows.get(n)) : own;
    // Hermite, with the ways of its neighbours at its ends.
    const [a, b] = [[(own[0] + last[0]) / 2, (own[1] + last[1]) / 2], [(own[0] + next[0]) / 2, (own[1] + next[1]) / 2]];
    const r0 = cell.before >= 0 ? cells[cell.before].radius : cell.radius * 1.5;
    // A tip tapers off.
    const r1 = until[n] === n ? cell.radius * 0.25 : cell.radius;
    const long = Math.hypot(...own);
    const first = points.length / 12;
    for (let k = 0; k <= FINE; k += 1) {
      const t = k / FINE;
      const [t2, t3] = [t * t, t * t * t];
      const at = [0, 1].map((i) => (2 * t3 - 3 * t2 + 1) * [cell.x0, cell.y0][i] + (t3 - 2 * t2 + t) * a[i] + (3 * t2 - 2 * t3) * [cell.x, cell.y][i] + (t3 - t2) * b[i]);
      const along = unit([0, 1].map((i) => (6 * t2 - 6 * t) * [cell.x0, cell.y0][i] + (3 * t2 - 4 * t + 1) * a[i] + (6 * t - 6 * t2) * [cell.x, cell.y][i] + (3 * t2 - 2 * t) * b[i]));
      for (const side of [-1, 1]) points.push(...at, -along[1], along[0], n, cell.before, t, side, cell.walked - long * (1 - t), r0 + (r1 - r0) * t, cell.depth, bodies[cell.body].hue);
      if (k < FINE) {
        const p = first + k * 2;
        order.push(p, p + 1, p + 2, p + 2, p + 1, p + 3);
      }
    }
  });
  return { points: new Float32Array(points), order: new Uint32Array(order) };
};

/** Prepares to draw these nerve cells. `states` has four numbers for each
 * segment: how far it has grown, how far an old one has fallen apart, how
 * bright a cut in it is, and how much it is lit up. */
export const scope = (canvas, tissue) => {
  const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, powerPreference: "high-performance" });
  if (!gl) return null;
  // More than white is only possible with these.
  const bright = gl.getExtension("EXT_color_buffer_float");
  gl.getExtension("OES_texture_float_linear");
  if ("drawingBufferColorSpace" in gl && matchMedia("(color-gamut: p3)").matches) gl.drawingBufferColorSpace = "display-p3";
  const [fibre, spot, body, flash] = [FIBRE, SPOT, BODY, FLASH].map((it) => program(gl, it));
  const [shrink, widen, show] = [SHRINK, WIDEN, SHOW].map((it) => program(gl, [SHEET, it]));

  const attribute = (nth, size, each, from, once) => {
    gl.enableVertexAttribArray(nth);
    gl.vertexAttribPointer(nth, size, gl.FLOAT, false, each * 4, from * 4);
    if (once) gl.vertexAttribDivisor(nth, 1);
  };
  const fill = (kind, numbers, use = gl.STATIC_DRAW) => {
    const made = gl.createBuffer();
    gl.bindBuffer(kind, made);
    gl.bufferData(kind, numbers, use);
    return made;
  };
  const { points, order } = ribbons(tissue);
  const fibres = gl.createVertexArray();
  gl.bindVertexArray(fibres);
  fill(gl.ARRAY_BUFFER, points);
  [[0, 2, 0], [1, 2, 2], [2, 4, 4], [3, 4, 8]].forEach(([nth, size, from]) => attribute(nth, size, 12, from));
  fill(gl.ELEMENT_ARRAY_BUFFER, order);

  const square = new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]);
  const behind = tissue.cells.flatMap(({ x, y, x0, y0, radius, depth, body: of }, n) =>
    depth > BEHIND ? [(x + x0) / 2, (y + y0) / 2, Math.hypot(x - x0, y - y0), n, radius, depth, tissue.bodies[of].hue] : []);
  const spots = gl.createVertexArray();
  gl.bindVertexArray(spots);
  fill(gl.ARRAY_BUFFER, square);
  attribute(0, 2, 2, 0);
  fill(gl.ARRAY_BUFFER, new Float32Array(behind));
  attribute(1, 4, 7, 0, true);
  attribute(2, 3, 7, 4, true);

  const bodies = gl.createVertexArray();
  gl.bindVertexArray(bodies);
  fill(gl.ARRAY_BUFFER, square);
  attribute(0, 2, 2, 0);
  const looks = new Float32Array(tissue.bodies.flatMap(({ x, y, radius, depth, hue }) => [x, y, radius, depth, hue, 0]));
  const lookBuffer = fill(gl.ARRAY_BUFFER, looks, gl.DYNAMIC_DRAW);
  attribute(1, 4, 6, 0, true);
  attribute(2, 2, 6, 4, true);

  const flashes = gl.createVertexArray();
  gl.bindVertexArray(flashes);
  fill(gl.ARRAY_BUFFER, square);
  attribute(0, 2, 2, 0);
  const sparks = new Float32Array(FLASHES * 4);
  const sparkBuffer = fill(gl.ARRAY_BUFFER, sparks, gl.DYNAMIC_DRAW);
  attribute(1, 4, 4, 0, true);
  const nothing = gl.createVertexArray();

  const down = Math.ceil(tissue.cells.length / ACROSS);
  const states = new Float32Array(ACROSS * down * 4);
  const paper = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, paper);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, ACROSS, down, 0, gl.RGBA, gl.FLOAT, states);
  for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.NEAREST);

  // The picture, and smaller and smaller ones of it for the haze.
  let sheets = [];
  const resize = () => {
    for (const { paint, easel } of sheets) {
      gl.deleteTexture(paint);
      gl.deleteFramebuffer(easel);
    }
    sheets = [];
    let [wide, high] = [canvas.width, canvas.height];
    while (sheets.length < 8 && Math.min(wide, high) > 8) {
      const paint = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, paint);
      if (bright) gl.texImage2D(gl.TEXTURE_2D, 0, gl.R11F_G11F_B10F, wide, high, 0, gl.RGB, gl.HALF_FLOAT, null);
      else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, wide, high, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.LINEAR);
      for (const name of [gl.TEXTURE_WRAP_S, gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D, name, gl.CLAMP_TO_EDGE);
      const easel = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, easel);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, paint, 0);
      sheets.push({ paint, easel, wide, high });
      // Nothing in the haze is sharp, so it begins at a quarter of the size.
      const less = sheets.length === 1 ? 4 : 2;
      [wide, high] = [Math.max(1, Math.round(wide / less)), Math.max(1, Math.round(high / less))];
    }
  };

  const onto = (sheet) => {
    gl.bindFramebuffer(gl.FRAMEBUFFER, sheet?.easel ?? null);
    gl.viewport(0, 0, sheet?.wide ?? canvas.width, sheet?.high ?? canvas.height);
  };
  const cover = (with_, from, size) => {
    gl.useProgram(with_.made);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, from.paint);
    gl.uniform1i(with_.at("from"), 0);
    if (size) gl.uniform2f(with_.at("step"), ...size);
  };

  const dyes = new Float32Array(DYES.flat());
  const draw = ({ time, focus, view, sparks: count }) => {
    if (sheets[0]?.wide !== canvas.width || sheets[0]?.high !== canvas.height) resize();
    const [middle, half] = [view.slice(0, 2), view[2]];
    const shape = canvas.width > canvas.height ? [canvas.width / canvas.height, 1] : [1, canvas.height / canvas.width];
    const using = (it) => {
      gl.useProgram(it.made);
      gl.uniform3f(it.at("view"), ...middle, half);
      gl.uniform2f(it.at("shape"), ...shape);
      gl.uniform1f(it.at("time"), time);
      gl.uniform1f(it.at("focus"), focus);
      gl.uniform1f(it.at("grain"), (2 * half) / Math.min(canvas.width, canvas.height));
      gl.uniform3fv(it.at("dyes"), dyes);
    };
    onto(sheets[0]);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    using(fibre);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, paper);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, ACROSS, down, gl.RGBA, gl.FLOAT, states);
    gl.uniform1i(fibre.at("states"), 0);
    gl.bindVertexArray(fibres);
    gl.drawElements(gl.TRIANGLES, order.length, gl.UNSIGNED_INT, 0);
    using(body);
    gl.bindVertexArray(bodies);
    gl.bindBuffer(gl.ARRAY_BUFFER, lookBuffer);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, looks);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, tissue.bodies.length);
    if (count > 0) {
      using(flash);
      gl.bindVertexArray(flashes);
      gl.bindBuffer(gl.ARRAY_BUFFER, sparkBuffer);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, sparks);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    }

    gl.bindVertexArray(nothing);
    gl.disable(gl.BLEND);
    for (let n = 1; n < sheets.length; n += 1) {
      onto(sheets[n]);
      cover(shrink, sheets[n - 1], [1 / sheets[n - 1].wide, 1 / sheets[n - 1].high]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      if (n > 1) continue;
      // What is out of focus has no detail either.
      gl.enable(gl.BLEND);
      using(spot);
      gl.bindTexture(gl.TEXTURE_2D, paper);
      gl.uniform1i(spot.at("states"), 0);
      gl.bindVertexArray(spots);
      gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, behind.length / 7);
      gl.bindVertexArray(nothing);
      gl.disable(gl.BLEND);
    }
    gl.enable(gl.BLEND);
    for (let n = sheets.length - 1; n > 1; n -= 1) {
      onto(sheets[n - 1]);
      cover(widen, sheets[n], [0.5 / sheets[n].wide, 0.5 / sheets[n].high]);
      gl.uniform1f(widen.at("much"), 0.58);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }
    gl.disable(gl.BLEND);
    onto(null);
    cover(show, sheets[0]);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, sheets[1].paint);
    gl.uniform1i(show.at("haze"), 1);
    gl.uniform1f(show.at("time"), time);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
  return { states, looks, sparks, draw };
};
