// Cells of a fruit fly that will become sperm, which are called germ cells:
// groups of sixteen that came from one cell and are still joined, by a strand that branches through all of them.

import { BEHIND, COMMON, VIEW } from "./microscope.js";
import { cut, dice, middle, rooms, rounded, scatter, settle } from "./plane.js";

const { PI, cos, sin, hypot, sqrt } = Math;
const EACH = 16;
// How far beyond its edge a cell is drawn, as a part of its size.
const OVER = 0.45;

const groups = (roll, wide, high, free, { apart, depth, some }) => {
  const reach = apart * 0.5;
  const inside = (x, y) => x > reach * 0.3 && x < wide - reach * 0.3 && y > reach * 0.3 && y < high - reach * 0.3 && free(x - reach * 0.8, y + reach * 0.8);
  const middles = settle(scatter(roll, apart, wide, high, inside), 3, (points) => rooms(points, apart * 0.56));
  return rooms(middles, apart * 0.56, null, apart * 0.045).flatMap((full, nth) => {
    if (full.length < 3 || roll() > some) return [];
    const room = rounded(full, 3);
    const at = middle(room);
    const far = room.reduce((sum, p) => sum + hypot(p[0] - at[0], p[1] - at[1]), 0) / room.length;
    const start = Array.from({ length: EACH }, (_, n) => {
      const [turn, r] = [n * 2.4 + nth, far * 0.23 * sqrt(n + 0.4)];
      return [at[0] + r * cos(turn) * 0.9, at[1] + r * sin(turn) * 0.9];
    });
    const share = (points) => points.map((p) => points.reduce((left, q) => (q === p || left.length < 3 ? left : cut(left, p, q)), room));
    const points = settle(start, 5, share);
    const [dye, deep] = [[0, 1, 2, 0, 3, 4][Math.floor(roll() * 6)], depth + (depth < BEHIND ? 0.13 * sin(nth * 1.9) : 0.15 * roll())];
    const cells = share(points).map((sides, n) => {
      const [x, y] = points[n];
      const size = sides.reduce((sum, p) => sum + hypot(p[0] - x, p[1] - y), 0) / sides.length;
      const turn = roll() * 2 * PI;
      return { x, y, sides: rounded(rounded(sides, 1, 0.1), 1), size, depth: deep, dye, seed: roll(), hub: [x + cos(turn) * size * 0.42, y + sin(turn) * size * 0.42] };
    });
    // Each joins the nearest that is already joined, which makes a tree.
    const joined = [0];
    const strands = [];
    while (joined.length < cells.length) {
      let best = [Infinity];
      for (const a of joined) cells.forEach((it, b) => {
        const long = hypot(it.x - cells[a].x, it.y - cells[a].y);
        if (!joined.includes(b) && long < best[0]) best = [long, a, b];
      });
      joined.push(best[2]);
      strands.push([best[1], best[2]]);
    }
    return [{ cells, strands }];
  });
};

const CELL = [`${COMMON}${VIEW}
layout(location = 0) in vec4 place; // of a corner, and of the middle
layout(location = 1) in vec4 of; // 1 in the middle and 0 at the edge, how far the edge is, size, number
layout(location = 2) in vec3 look; // depth, dye, seed
out vec2 inside;
out float edge;
flat out float high;
flat out vec4 state;
flat out vec3 also;
flat out vec3 dye;
void main() {
  state = get(of.w);
  float size = state.y > 0.0 ? 1.0 : mix(0.3, 1.0, state.x);
  inside = place.xy - place.zw;
  edge = of.x;
  high = of.y;
  also = vec3(soften(look.x), look.z, of.z);
  // Only what falls apart needs the room around it.
  if (edge < 0.0 && state.y <= 0.0) {
    float over = min(${OVER}, (also.x * 1.6 + grain + 1.0) / high);
    inside *= (1.0 + over) / ${1 + OVER};
    edge = -over;
  }
  dye = dyes[int(look.y)];
  gl_Position = seen(place.zw + inside * size, look.x);
}`, `${COMMON}
in vec2 inside;
in float edge;
flat in float high;
flat in vec4 state;
flat in vec3 also;
flat in vec3 dye;
uniform float grain;
out vec4 light;
void main() {
  float blur = also.x, seed = also.y, size = also.z;
  float soft = max(blur, grain * 0.6);
  float grown = clamp(state.x, 0.0, 1.0), gone = state.y;
  float d = edge * high;
  float r = length(inside);
  vec3 c = vec3(0);
  if (grown > 0.003 && gone <= 0.0) {
    float in_ = smoothstep(-soft, soft, d);
    float thin = sqrt(0.5 + soft * soft);
    float speck = noise(inside * 0.42 + seed * 90.0), fine = noise(inside * 1.1 + seed * 40.0);
    float core = 1.0 - smoothstep(size * 0.5 - soft, size * 0.5 + soft, r);
    c += dye * in_ * (0.03 + 0.24 * speck * speck + 0.05 * fine) * (1.0 - 0.85 * core);
    c += dye * exp(-0.5 * (d - 0.8) * (d - 0.8) / (thin * thin)) * 0.17 / thin;
    float knots = noise(inside * 0.7 + seed * 70.0);
    c += (dye * 0.3 + vec3(0.06, 0.12, 0.6)) * core * (0.14 + 1.1 * knots * knots);
    // Young ones are small and full of light. They fade to their own dye.
    float young = 1.0 - smoothstep(0.5, 1.0, grown);
    c += (dye * 0.6 + vec3(0.3)) * in_ * young * 0.7;
    c *= (0.85 + 0.75 * state.w) * smoothstep(0.0, 0.12, grown);
  }
  if (gone > 0.0) {
    float whole = 1.0 - smoothstep(0.0, 0.22, gone);
    c += dye * smoothstep(-soft, soft, d) * 0.55 * whole;
    for (float k = 0.0; k < 8.0; k += 1.0) {
      float s = hash(k + seed * 31.0), u = hash(k * 1.7 + seed * 11.0), v = hash(k * 2.9 + seed * 5.0);
      vec2 at = vec2(cos(s * 6.283), sin(s * 6.283)) * size * mix(0.35, 1.0, sqrt(gone)) * sqrt(u);
      float b = size * (0.13 + 0.16 * v) * (1.0 - 0.55 * gone);
      float w = sqrt(b * b * 0.4 + soft * soft);
      vec2 off = inside - at;
      float last = 0.5 + 0.5 * v;
      c += mix(dye, vec3(0.3, 0.45, 1.0), k < 3.0 ? 0.6 : 0.0) * 1.5 * b * b * 0.4 / (w * w) * exp(-0.5 * dot(off, off) / (w * w)) * (1.0 - whole * 0.6) * (1.0 - smoothstep(last * 0.45, last, gone));
    }
    c *= smoothstep(-0.45, -0.25, edge);
    c += vec3(0.75, 0.85, 1.0) * state.z * 2.0 * exp(-r * r / (size * size) * 1.6) * smoothstep(-0.45, -0.2, edge);
  }
  light = vec4(c, 1);
}`];

const STRAND = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 ends;
layout(location = 2) in vec4 of; // the two cells, depth, seed
out vec2 inside;
flat out vec4 look; // length, blur, how much is there, seed
void main() {
  vec4 a = get(of.x), b = get(of.y);
  vec2 way = ends.zw - ends.xy;
  float far = length(way);
  vec2 x = way / far, y = vec2(-x.y, x.x);
  float blur = soften(of.z), room = 5.0 + blur * 2.4;
  inside = vec2(far * 0.5 + corner.x * (far * 0.5 + room), corner.y * room);
  float there = min(a.x * step(a.y, 0.0), b.x * step(b.y, 0.0));
  look = vec4(far, blur, smoothstep(0.1, 0.9, there) * (1.0 + 0.9 * max(a.w, b.w)), of.w);
  gl_Position = seen(ends.xy + x * inside.x + y * inside.y, of.z);
}`, `${COMMON}
in vec2 inside;
flat in vec4 look;
out vec4 light;
void main() {
  float bend = sin(clamp(inside.x / look.x, 0.0, 1.0) * 3.1416) * (look.w - 0.5) * 4.0;
  float beyond = max(max(-inside.x, inside.x - look.x), 0.0);
  // It is widest inside a cell, and narrow where it goes through the wall.
  float r = mix(1.05, 0.5, sin(clamp(inside.x / look.x, 0.0, 1.0) * 3.1416));
  float wide = sqrt(r * r * 0.5 + look.y * look.y);
  float d = length(vec2(beyond, inside.y - bend));
  light = vec4(vec3(1.0, 0.62, 0.32) * r / wide * exp(-0.5 * d * d / (wide * wide)) * look.z * 0.8, 1);
}`];

/** The germ cells for a field of this size. */
export const shape = (wide, high, free) => {
  const roll = dice(29);
  const back = groups(roll, wide, high, free, { apart: 190, depth: 0.8, some: 0.75 });
  const front = groups(roll, wide, high, free, { apart: 112, depth: 0.05, some: 0.88 });
  const all = [...back, ...front];
  const first = (n) => n - (n % EACH);
  return {
    cells: all.flatMap((it) => it.cells),
    strands: all.flatMap((it, nth) => it.strands.map((pair) => pair.map((n) => nth * EACH + n))),
    sizes: all.map(() => EACH),
    takes: (n) => [first(n), first(n) + EACH - 1],
  };
};

/** What to draw of them. */
export const paint = (scope, { cells, strands }) => {
  const points = [];
  cells.forEach(({ x, y, sides, size, depth, dye, seed }, n) => {
    if (depth > BEHIND) return;
    sides.forEach((a, i) => {
      const b = sides[(i + 1) % sides.length];
      const long = hypot(b[0] - a[0], b[1] - a[1]) || 1;
      const high = Math.abs((b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1])) / long;
      const out = ([u, v]) => [x + (u - x) * (1 + OVER), y + (v - y) * (1 + OVER)];
      for (const [p, edge] of [[[x, y], 1], [out(a), -OVER], [out(b), -OVER]]) points.push(...p, x, y, edge, high, size, n, depth, dye, seed);
    });
  });
  const behind = cells.flatMap(({ x, y, size, depth, dye }, n) => (depth > BEHIND ? [{ x, y, long: size * 1.1, n, radius: size * 0.3, depth, dye }] : []));
  const near = strands.flatMap(([a, b]) => (cells[a].depth > BEHIND ? [] : [...cells[a].hub, ...cells[b].hub, a, b, cells[a].depth, cells[b].seed]));
  return { film: scope.film(cells.length), sharp: [scope.mesh(CELL, points, [4, 4, 3]), scope.squares(STRAND, near, [4, 4])], soft: [scope.spots(behind)], mist: 0.42 };
};
