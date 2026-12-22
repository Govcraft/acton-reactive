// How nerve cells look under the microscope.

import { BEHIND, COMMON, VIEW } from "./microscope.js";

const FIBRE = [`${COMMON}${VIEW}
layout(location = 0) in vec2 at;
layout(location = 1) in vec2 side;
layout(location = 2) in vec4 of; // number, the one before, how far along it, -1 or 1
layout(location = 3) in vec4 look; // length so far, radius, depth, dye
out vec2 inside; // along and across
flat out float number;
out vec4 state;
out float radius;
out float blur;
flat out vec3 dye;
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

const BODY = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 body; // place, radius, depth
layout(location = 2) in vec2 kind; // dye, and how lively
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
  return { points, order };
};

/** What to draw of these nerve cells. */
export const fibres = (scope, tissue) => {
  const { cells, bodies } = tissue;
  const { points, order } = ribbons(tissue);
  const behind = cells.flatMap(({ x, y, x0, y0, radius, depth, body }, n) =>
    depth > BEHIND ? [{ x: (x + x0) / 2, y: (y + y0) / 2, long: Math.hypot(x - x0, y - y0), n, radius, depth, dye: bodies[body].hue }] : []);
  return {
    film: scope.film(cells.length),
    sharp: [
      scope.mesh(FIBRE, points, [2, 2, 4, 4], order),
      scope.squares(BODY, bodies.flatMap(({ x, y, radius, depth, hue }) => [x, y, radius, depth, hue, 0]), [4, 2]),
    ],
    soft: [scope.spots(behind)],
    mist: 0.58,
  };
};
