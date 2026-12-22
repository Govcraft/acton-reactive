// The microscope. It draws tissues that glow in the dark, and only adds
// light, as a real one does: what is out of focus spreads the same light
// over a wider place. What a tissue looks like is up to its own layers.

const ACROSS = 128;
const GRAINS = 256;
/** The most flashes at once. */
export const FLASHES = 48;
/** From this depth on a cell is only a soft spot. */
export const BEHIND = 0.5;

// The dyes, as light.
const DYES = [[0.05, 1, 0.3], [1, 0.07, 0.56], [0.05, 0.36, 1], [1, 0.42, 0.04], [0.5, 0.14, 1]];

export const COMMON = `#version 300 es
precision highp float;
precision highp sampler2D;
float hash(float n) { return fract(sin(n * 127.1) * 43758.5453); }
float hash2(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
uniform sampler2D grains;
// Reading it is much faster than working it out for every pixel.
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return textureLod(grains, (i + f + 0.5) / ${GRAINS}.0, 0.0).r;
}
`;

// From a place in the field to the screen. The tissue moves a little, and
// what is nearer moves more.
export const VIEW = `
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
uniform vec3 dyes[5];
uniform sampler2D states;
// How far a cell has grown, how far an old one has fallen apart, how bright
// a cut in it is, and how much it is lit up.
vec4 get(float n) { int i = int(n); return texelFetch(states, ivec2(i % ${ACROSS}, i / ${ACROSS}), 0); }
float soften(float depth) { return 0.35 + 9.5 * abs(depth - focus); }
`;

// Out of focus a cell, or a segment of a fibre, is a soft round spot. Many
// in a row make a smooth band without corners or ends.
const SPOT = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 of; // place, length, number
layout(location = 2) in vec3 look; // radius, depth, dye
out vec2 inside;
flat out vec3 shine;
void main() {
  vec4 state = get(of.w);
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

const square = new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]);

/** Prepares to draw on this canvas. */
export const microscope = (canvas) => {
  const gl = canvas.getContext("webgl2", { antialias: false, alpha: false, powerPreference: "high-performance" });
  if (!gl) return null;
  // More than white is only possible with these.
  const bright = gl.getExtension("EXT_color_buffer_float");
  gl.getExtension("OES_texture_float_linear");
  if ("drawingBufferColorSpace" in gl && matchMedia("(color-gamut: p3)").matches) gl.drawingBufferColorSpace = "display-p3";

  const fill = (kind, numbers, use = gl.STATIC_DRAW) => {
    const made = gl.createBuffer();
    gl.bindBuffer(kind, made);
    gl.bufferData(kind, numbers, use);
    return made;
  };
  const attributes = (from, sizes, once) => {
    const each = sizes.reduce((a, b) => a + b, 0);
    let at = 0;
    sizes.forEach((size, n) => {
      gl.enableVertexAttribArray(from + n);
      gl.vertexAttribPointer(from + n, size, gl.FLOAT, false, each * 4, at * 4);
      if (once) gl.vertexAttribDivisor(from + n, 1);
      at += size;
    });
    return each;
  };

  /** Something to draw with these shaders: triangles whose corners have
   * attributes of these sizes. */
  const mesh = (shaders, points, sizes, order) => {
    const array = gl.createVertexArray();
    gl.bindVertexArray(array);
    fill(gl.ARRAY_BUFFER, new Float32Array(points));
    const count = points.length / attributes(0, sizes);
    if (order) fill(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(order));
    const run = () => (order ? gl.drawElements(gl.TRIANGLES, order.length, gl.UNSIGNED_INT, 0) : gl.drawArrays(gl.TRIANGLES, 0, count));
    return { with: program(gl, shaders), array, run };
  };
  /** The same for many squares, each with attributes of these sizes. The
   * first attribute is the corner, from -1 to 1. */
  const squares = (shaders, looks, sizes, moving = false) => {
    const array = gl.createVertexArray();
    gl.bindVertexArray(array);
    fill(gl.ARRAY_BUFFER, square);
    attributes(0, [2]);
    const numbers = new Float32Array(looks);
    const buffer = fill(gl.ARRAY_BUFFER, numbers, moving ? gl.DYNAMIC_DRAW : gl.STATIC_DRAW);
    const each = attributes(1, sizes, true);
    const run = (count = numbers.length / each) => {
      if (moving) {
        gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
        gl.bufferSubData(gl.ARRAY_BUFFER, 0, numbers);
      }
      if (count > 0) gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, count);
    };
    return { with: program(gl, shaders), array, run, numbers };
  };
  /** Cells out of focus: { x, y, long, n, radius, depth, dye } each. */
  const spots = (cells) => squares(SPOT, cells.flatMap((it) => [it.x, it.y, it.long, it.n, it.radius, it.depth, it.dye]), [4, 3]);

  /** Room for four numbers for each cell, which its layers can read. */
  const film = (cells) => {
    const down = Math.ceil(cells / ACROSS);
    const states = new Float32Array(ACROSS * down * 4);
    const paper = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, paper);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, ACROSS, down, 0, gl.RGBA, gl.FLOAT, states);
    for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.NEAREST);
    const load = () => {
      gl.bindTexture(gl.TEXTURE_2D, paper);
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, ACROSS, down, gl.RGBA, gl.FLOAT, states);
    };
    return { states, paper, load };
  };

  const [shrink, widen, show] = [SHRINK, WIDEN, SHOW].map((it) => program(gl, [SHEET, it]));
  const flashes = squares(FLASH, new Float32Array(FLASHES * 4), [4], true);
  const nothing = gl.createVertexArray();

  const grains = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, grains);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, GRAINS, GRAINS, 0, gl.RED, gl.UNSIGNED_BYTE, Uint8Array.from({ length: GRAINS * GRAINS }, () => Math.random() * 256));
  for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.LINEAR);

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

  /** Draws a tissue: its `sharp` layers, and those that are `soft`. The more
   * `mist`, the further its light spreads. */
  const draw = ({ film, sharp, soft, mist = 0.58 }, { time, focus, view, sparks }) => {
    if (sheets[0]?.wide !== canvas.width || sheets[0]?.high !== canvas.height) resize();
    const [middle, half] = [view.slice(0, 2), view[2]];
    const shape = canvas.width > canvas.height ? [canvas.width / canvas.height, 1] : [1, canvas.height / canvas.width];
    const put = (layer, count) => {
      const { made, at } = layer.with;
      gl.useProgram(made);
      gl.uniform3f(at("view"), ...middle, half);
      gl.uniform2f(at("shape"), ...shape);
      gl.uniform1f(at("time"), time);
      gl.uniform1f(at("focus"), focus);
      gl.uniform1f(at("grain"), (2 * half) / Math.min(canvas.width, canvas.height));
      gl.uniform3fv(at("dyes"), dyes);
      gl.uniform1i(at("states"), 0);
      gl.uniform1i(at("grains"), 2);
      gl.bindVertexArray(layer.array);
      layer.run(count);
    };
    gl.activeTexture(gl.TEXTURE2);
    gl.bindTexture(gl.TEXTURE_2D, grains);
    gl.activeTexture(gl.TEXTURE0);
    film.load();
    onto(sheets[0]);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    for (const layer of sharp) put(layer);
    if (sparks > 0) put(flashes, sparks);

    for (let n = 1; n < sheets.length; n += 1) {
      gl.disable(gl.BLEND);
      gl.bindVertexArray(nothing);
      onto(sheets[n]);
      cover(shrink, sheets[n - 1], [1 / sheets[n - 1].wide, 1 / sheets[n - 1].high]);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
      if (n > 1) continue;
      // What is out of focus has no detail either.
      gl.enable(gl.BLEND);
      gl.bindTexture(gl.TEXTURE_2D, film.paper);
      for (const layer of soft) put(layer);
    }
    gl.bindVertexArray(nothing);
    gl.enable(gl.BLEND);
    for (let n = sheets.length - 1; n > 1; n -= 1) {
      onto(sheets[n - 1]);
      cover(widen, sheets[n], [0.5 / sheets[n].wide, 0.5 / sheets[n].high]);
      gl.uniform1f(widen.at("much"), mist);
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
  return { mesh, squares, spots, film, draw, sparks: flashes.numbers };
};
