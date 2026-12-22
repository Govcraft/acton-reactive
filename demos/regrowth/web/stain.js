// Draws one tissue on the graphics card. The shapes never change. What
// changes is a few numbers for each cell: how far it has grown, how far it
// has fallen apart, and whether it was hurt or the pointer is on it.

import { HIGH, WIDE } from "./layout.js";

const ACROSS = 64;

const VERTEX = `#version 300 es
precision highp float;
layout(location = 0) in vec2 place;
layout(location = 1) in vec2 middle;
layout(location = 2) in vec2 heart;
layout(location = 3) in vec3 oval;
layout(location = 4) in vec3 cell; // number, kind, 1 in the middle and 0 at the edge
uniform sampler2D states;
uniform vec2 field;
uniform float time;
out vec2 at;
out vec2 inHeart;
out float edge;
flat out vec4 state;
flat out float kind;
flat out float seed;

void main() {
  int n = int(cell.x);
  state = n < 0 ? vec4(1, 0, 0, 0) : texelFetch(states, ivec2(n % ${ACROSS}, n / ${ACROSS}), 0);
  kind = cell.y;
  edge = cell.z;
  seed = fract(float(n) * 0.61803);
  float size = n < 0 ? 1.0 : mix(0.3, 1.0, state.x);
  if (state.y > 0.0) size = 1.0 - (state.z > 0.5 ? 0.5 : 0.3) * state.y;
  vec2 from = state.y > 0.0 ? heart : middle;
  vec2 to = from + (place - from) * size;
  // Living tissue is never quite still. Neighbours move together.
  to += 0.32 * vec2(sin(time * 0.9 + place.x * 0.09 + place.y * 0.13), cos(time * 0.7 + place.y * 0.1 - place.x * 0.07));
  vec2 off = (place - heart) ;
  float c = cos(oval.z), s = sin(oval.z);
  inHeart = vec2(c * off.x + s * off.y, c * off.y - s * off.x) / oval.xy;
  at = place;
  gl_Position = vec4(to.x / field.x * 2.0 - 1.0, 1.0 - to.y / field.y * 2.0, 0, 1);
}`;

const FRAGMENT = `#version 300 es
precision highp float;
in vec2 at;
in vec2 inHeart;
in float edge;
flat in vec4 state;
flat in float kind;
flat in float seed;
out vec4 colour;

float hash(vec2 p) {
  p = fract(p * vec2(123.34, 456.21));
  p += dot(p, p + 45.32);
  return fract(p.x * p.y);
}
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p);
  f = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + vec2(1, 1)), f.x), f.y);
}

void main() {
  float grain = 0.6 * noise(at * 1.1) + 0.4 * noise(at * 2.9 + 7.0);
  float uneven = noise(at * 0.028 + 3.0);
  vec3 body, wall, core = vec3(0.32, 0.17, 0.56);
  float hearts = 1.0;
  if (kind < 0.5) { body = mix(vec3(0.95, 0.72, 0.82), vec3(0.86, 0.47, 0.66), uneven); wall = vec3(0.64, 0.2, 0.42); }
  else if (kind < 1.5) { body = mix(vec3(0.91, 0.82, 0.93), vec3(0.79, 0.62, 0.84), uneven); wall = vec3(0.5, 0.3, 0.62); core = vec3(0.38, 0.22, 0.6); }
  else if (kind < 2.5) { body = mix(vec3(0.96, 0.75, 0.78), vec3(0.9, 0.55, 0.62), uneven); wall = vec3(0.72, 0.33, 0.44); }
  else if (kind < 3.5) { body = mix(vec3(0.91, 0.62, 0.72), vec3(0.8, 0.42, 0.57), uneven); wall = vec3(0.56, 0.18, 0.36); }
  else if (kind < 4.5) { body = mix(vec3(0.66, 0.83, 0.9), vec3(0.42, 0.67, 0.8), uneven); wall = vec3(0.24, 0.5, 0.66); core = vec3(0.13, 0.27, 0.5); }
  else if (kind < 5.5) { body = mix(vec3(0.985, 0.91, 0.94), vec3(0.96, 0.83, 0.89), uneven); wall = vec3(0.83, 0.55, 0.68); hearts = 0.0; }
  else { body = vec3(0.965, 0.925, 0.965); wall = vec3(0.7, 0.58, 0.78); hearts = 0.0; }

  vec3 c = body * (0.9 + 0.2 * grain);
  float d = length(inHeart) + 0.12 * (noise(at * 0.9 + seed * 40.0) - 0.5);
  float soft = max(fwidth(d), 0.05);
  float nucleus = hearts * (1.0 - smoothstep(1.0 - soft, 1.0 + soft, d));
  float clumps = smoothstep(0.42, 0.72, noise(at * 1.7 + seed * 90.0));
  c = mix(c, core * (1.12 - 0.5 * clumps), nucleus * 0.94);

  // Membranes are as thin as the screen lets them be, but no thinner than
  // they are in life.
  float slope = max(fwidth(edge), 1e-4);
  float thin = max(slope * 1.1, hearts > 0.0 ? 0.085 : 0.012);
  c = mix(wall, c, smoothstep(0.0, thin, edge));

  // New cells are pale, and take up the stain as they grow.
  float grown = state.x;
  c = mix(vec3(1.0, 0.975, 0.985), c, 0.28 + 0.72 * grown);
  if (state.w > 0.5) c = mix(c, vec3(0.17, 0.1, 0.29), 0.45);
  float shown = 1.0;
  float gone = state.y;
  if (gone > 0.0) {
    if (state.z > 0.5) {
      c = mix(vec3(0.82, 0.07, 0.3), c * vec3(0.8, 0.2, 0.4), nucleus);
      shown = smoothstep(gone * 1.25 - 0.25, gone * 1.25, noise(at * 1.3 + seed * 30.0) * 0.9 + 0.1);
    } else {
      c = mix(c, vec3(0.72, 0.6, 0.7), 0.55 * gone);
      shown = 1.0 - gone * gone;
    }
  }
  colour = vec4(c * shown, shown);
}`;

const ROD = `#version 300 es
precision highp float;
layout(location = 0) in vec2 place;
layout(location = 1) in vec2 ends;
uniform sampler2D states;
uniform vec2 field;
uniform float time;
out float shown;
float there(int n) {
  vec4 s = texelFetch(states, ivec2(n % ${ACROSS}, n / ${ACROSS}), 0);
  return s.y > 0.0 ? 0.0 : s.x;
}
void main() {
  shown = min(there(int(ends.x)), there(int(ends.y)));
  vec2 to = place + 0.32 * vec2(sin(time * 0.9 + place.x * 0.09 + place.y * 0.13), cos(time * 0.7 + place.y * 0.1 - place.x * 0.07));
  gl_Position = vec4(to.x / field.x * 2.0 - 1.0, 1.0 - to.y / field.y * 2.0, 0, 1);
}`;

const RED = `#version 300 es
precision highp float;
in float shown;
out vec4 colour;
void main() { colour = vec4(vec3(0.8, 0.12, 0.38), 1.0) * shown * 0.9; }`;

const program = (gl, vertex, fragment) => {
  const made = gl.createProgram();
  for (const [type, text] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, text);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    gl.attachShader(made, shader);
  }
  gl.linkProgram(made);
  const at = (name) => gl.getUniformLocation(made, name);
  return { made, states: at("states"), field: at("field"), time: at("time") };
};

const buffer = (gl, numbers, sizes) => {
  const array = gl.createVertexArray();
  gl.bindVertexArray(array);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(numbers), gl.STATIC_DRAW);
  const each = sizes.reduce((a, b) => a + b, 0);
  let from = 0;
  sizes.forEach((size, i) => {
    gl.enableVertexAttribArray(i);
    gl.vertexAttribPointer(i, size, gl.FLOAT, false, each * 4, from * 4);
    from += size;
  });
  return { array, count: numbers.length / each };
};

/** Prepares to draw this tissue. `states` has four numbers for each cell:
 * grown and gone, 0 to 1, and hurt and pointed at, 0 or 1. */
export const stain = (canvas, tissue) => {
  const gl = canvas.getContext("webgl2", { antialias: true, premultipliedAlpha: true });
  if (!gl) return null;
  const numbers = [];
  const fan = ({ at, shape, heart, kind }, n) => {
    const oval = heart ? [...heart.at, heart.wide, heart.high, heart.turn] : [...at, 1, 1, 0];
    shape.forEach((a, i) => {
      const b = shape[(i + 1) % shape.length];
      for (const [p, inner] of [[at, 1], [a, 0], [b, 0]]) numbers.push(...p, ...at, ...oval, n, kind, inner);
    });
  };
  tissue.under.forEach((it) => fan(it, -1));
  tissue.cells.forEach(fan);
  const cells = buffer(gl, numbers, [2, 2, 2, 3, 3]);

  const rods = [];
  for (const [a, b] of tissue.bridges.map((pair) => pair.map((n) => n - tissue.first))) {
    const [p, q] = [tissue.cells[a].at, tissue.cells[b].at];
    const long = Math.hypot(q[0] - p[0], q[1] - p[1]);
    const [x, y] = [(q[0] - p[0]) / long, (q[1] - p[1]) / long];
    const on = (t, side) => [p[0] + x * t - y * side, p[1] + y * t + x * side, a, b];
    const [from, to, w] = [Math.min(3.1, long * 0.36), long - Math.min(3.1, long * 0.36), 0.62];
    for (const corner of [on(from, -w), on(to, -w), on(to, w), on(from, -w), on(to, w), on(from, w)]) rods.push(...corner);
  }
  const bridges = rods.length > 0 ? buffer(gl, rods, [2, 2]) : null;

  const [draws, joins] = [program(gl, VERTEX, FRAGMENT), program(gl, ROD, RED)];
  const down = Math.ceil(tissue.cells.length / ACROSS);
  const states = new Float32Array(ACROSS * down * 4);
  gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA32F, ACROSS, down, 0, gl.RGBA, gl.FLOAT, states);
  for (const name of [gl.TEXTURE_MIN_FILTER, gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D, name, gl.NEAREST);
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);

  const draw = (time) => {
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, ACROSS, down, gl.RGBA, gl.FLOAT, states);
    for (const [{ made, field, time: clock }, shapes] of [[draws, cells], [joins, bridges]]) {
      if (!shapes) continue;
      gl.useProgram(made);
      gl.uniform2f(field, WIDE, HIGH);
      gl.uniform1f(clock, time);
      gl.bindVertexArray(shapes.array);
      gl.drawArrays(gl.TRIANGLES, 0, shapes.count);
    }
  };
  return { states, draw };
};
