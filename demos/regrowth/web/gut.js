// The lining of a gut, cut across its villi. Each is a ring of tall cells
// that look outwards, where the food is.

import { BEHIND, COMMON, VIEW } from "./microscope.js";
import { dice, middle, rooms, scatter, settle } from "./plane.js";

const { PI, cos, sin, hypot, min, max, round, abs } = Math;
const TURN = 2 * PI;

/** Rings of cells about `apart` from each other. */
const rings = (roll, wide, high, free, { apart, tall, across, depth }) => {
  const reach = apart * 0.5;
  const inside = (x, y) => x > 0 && x < wide && y > 0 && y < high && free(x - reach * 0.8, y + reach * 0.8);
  const middles = settle(scatter(roll, apart, wide, high, inside), 1, (points) => rooms(points, apart * 0.62));
  return rooms(middles, apart * 0.62, null, apart * 0.035).flatMap((room, nth) => {
    if (room.length < 3) return [];
    const at = middle(room);
    // How far the room goes in each direction, evened out.
    const far = (turn) => {
      const [dx, dy] = [cos(turn), sin(turn)];
      let best = apart;
      room.forEach((a, i) => {
        const b = room[(i + 1) % room.length];
        const [ex, ey] = [b[0] - a[0], b[1] - a[1]];
        const cross = dx * ey - dy * ex;
        if (abs(cross) < 1e-9) return;
        const t = ((a[0] - at[0]) * ey - (a[1] - at[1]) * ex) / cross;
        if (t > 0) best = min(best, t);
      });
      return best;
    };
    const even = (turn) => {
      let sum = 0;
      for (let k = -4; k <= 4; k += 1) sum += far(turn + k * 0.13);
      return min(sum / 9, far(turn) * 0.99);
    };
    const wave = roll() * 9;
    const edge = Array.from({ length: 180 }, (_, n) => {
      const turn = (n / 180) * TURN;
      const r = even(turn) * (0.93 + 0.05 * sin(turn * 3 + wave) + 0.03 * sin(turn * 5 - wave));
      return [at[0] + r * cos(turn), at[1] + r * sin(turn)];
    });
    // Cells of the same width all the way around.
    const walked = [0];
    edge.forEach((p, n) => walked.push(walked[n] + hypot(edge[(n + 1) % 180][0] - p[0], edge[(n + 1) % 180][1] - p[1])));
    const count = max(14, round(walked[180] / across));
    const on = (part) => {
      const want = (((part % 1) + 1) % 1) * walked[180];
      const n = max(0, walked.findIndex((it) => it > want) - 1);
      const t = (want - walked[n]) / (walked[n + 1] - walked[n]);
      const [a, b] = [edge[n], edge[(n + 1) % 180]];
      return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    };
    const own = depth + (depth < BEHIND ? 0.12 * sin(nth * 2.4) : 0.12 * roll());
    return [Array.from({ length: count }, (_, n) => {
      const [a, b] = [on(n / count), on((n + 1) / count)];
      const width = hypot(b[0] - a[0], b[1] - a[1]);
      // Out of the ring, at right angles to its edge.
      const up = [(b[1] - a[1]) / width, (a[0] - b[0]) / width];
      const top = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
      const size = tall * (0.94 + 0.12 * roll());
      const foot = [top[0] - up[0] * size, top[1] - up[1] * size];
      const from = hypot(top[0] - at[0], top[1] - at[1]);
      const narrow = width * max(0.35, (from - size) / from);
      return { x: (top[0] + foot[0]) / 2, y: (top[1] + foot[1]) / 2, foot, up, narrow, width, tall: size, depth: own, seed: roll() };
    })];
  });
};

const CELL = [`${COMMON}${VIEW}
layout(location = 0) in vec2 corner;
layout(location = 1) in vec4 stand; // its foot, and which way is up
layout(location = 2) in vec4 size; // how wide its foot and its top are, how tall, number
layout(location = 3) in vec2 more; // depth, seed
out vec2 inside; // from the middle of the foot, across and up
flat out vec4 of;
flat out vec4 state;
flat out vec2 also;
void main() {
  state = get(size.w);
  float blur = soften(more.x);
  float room = 3.0 + blur * 2.2 + grain;
  float up = mix(-room, size.z + 4.0 + room + (state.y > 0.0 ? 34.0 : 0.0), corner.y * 0.5 + 0.5);
  float wide = mix(size.x, size.y, up / size.z) * 0.5 + room + (state.y > 0.0 ? 5.0 : 0.0);
  inside = vec2(corner.x * wide, up);
  of = size;
  also = vec2(blur, more.y);
  vec2 y = stand.zw, x = vec2(-y.y, y.x);
  gl_Position = seen(stand.xy + x * inside.x + y * inside.y, more.x);
}`, `${COMMON}
in vec2 inside;
flat in vec4 of;
flat in vec4 state;
flat in vec2 also;
uniform float grain;
out vec4 light;
const vec3 WALL = vec3(0.03, 0.9, 0.32), BRUSH = vec3(1.0, 0.05, 0.42), CORE = vec3(0.1, 0.2, 1.0);
float line(float d, float wide) { return exp(-0.5 * d * d / (wide * wide)); }
void main() {
  float blur = also.x, seed = also.y;
  float soft = max(blur, grain * 0.6);
  float grown = clamp(state.x, 0.0, 1.0);
  vec3 c = vec3(0);
  if (grown > 0.003) {
    // A new cell rises from the foot, between its neighbours.
    float tall = of.z * mix(0.22, 1.0, grown);
    float y = inside.y / tall;
    float half_ = mix(of.x, of.y, inside.y / of.z) * 0.5 * mix(0.75, 1.0, grown);
    float side = half_ - abs(inside.x);
    float in_ = smoothstep(-soft, soft, side) * smoothstep(-soft, soft, inside.y) * smoothstep(-soft, soft, tall - inside.y);
    float thin = sqrt(0.2 + soft * soft);
    float along = smoothstep(-soft, soft, inside.y) * smoothstep(-soft, soft, tall - inside.y);
    float wall = line(side - 0.55, thin) * along + line(inside.y - 0.6, thin) * 0.7 * smoothstep(-soft, soft, side);
    float speck = noise(inside * 0.5 + seed * 90.0);
    c += WALL * (wall * 0.17 / thin + in_ * (0.008 + 0.07 * speck * speck));
    // The brush border, where a cell takes in food.
    float brush = sqrt(1.5 + soft * soft);
    float hairs = 0.7 + 0.6 * noise(vec2(inside.x * 1.9 + seed * 50.0, 3.0));
    c += BRUSH * line(inside.y - tall - 0.8, brush) * smoothstep(-soft - 0.4, soft + 0.4, side + 0.4) * hairs * 1.05 / brush;
    // The nucleus lies low.
    vec2 heart = (inside - vec2(0, tall * (0.33 + 0.09 * sin(seed * 40.0)))) / vec2(half_ * 0.72, of.z * 0.17 * mix(0.6, 1.0, grown));
    float ball = 1.0 - smoothstep(1.0 - soft * 0.3 - 0.12, 1.0 + soft * 0.3 + 0.12, length(heart));
    float knots = noise(inside * 0.95 + seed * 70.0);
    c += CORE * ball * (0.22 + 1.0 * knots * knots);
    // While it grows it is full of light.
    float young = 1.0 - smoothstep(0.55, 1.0, grown);
    c += (WALL * 0.5 + vec3(0.4)) * in_ * young * (0.25 + 0.5 * y);
    c *= (0.8 + 0.7 * state.w) * smoothstep(0.0, 0.12, grown);
    c += (vec3(0.6, 0.75, 1.0)) * in_ * state.w * 0.14;
  }
  // A dead one is pushed out of the ring and falls to pieces.
  float gone = state.y;
  if (gone > 0.0) {
    float whole = 1.0 - smoothstep(0.0, 0.3, gone);
    vec2 middle = vec2(0, of.z * 0.5 + 30.0 * gone * (1.4 - 0.4 * gone));
    for (float k = 0.0; k < 9.0; k += 1.0) {
      float s = hash(k + seed * 31.0), u = hash(k * 1.7 + seed * 11.0), v = hash(k * 2.9 + seed * 5.0);
      vec2 at = middle + vec2((s - 0.5) * (of.y * 0.8 + 12.0 * gone), (u - 0.5) * of.z * mix(1.0, 0.75, gone));
      float r = (1.5 + 2.1 * v) * (1.0 - 0.5 * gone) + whole * 1.8;
      float w = sqrt(r * r * 0.4 + soft * soft);
      vec2 off = inside - at;
      float last = 0.55 + 0.45 * u;
      c += mix(k < 4.0 ? CORE : WALL, BRUSH, k > 6.5 ? 1.0 : 0.0) * 1.5 * r * r * 0.4 / (w * w) * exp(-0.5 * dot(off, off) / (w * w)) * (1.0 - smoothstep(last * 0.5, last, gone));
    }
    vec2 off = inside - vec2(0, of.z * 0.5);
    c += vec3(0.7, 0.8, 1.0) * state.z * 2.2 * exp(-dot(off, off) * 0.03);
  }
  light = vec4(c, 1);
}`];

/** The lining for a field of this size. */
export const shape = (wide, high, free) => {
  const roll = dice(11);
  const back = rings(roll, wide, high, free, { apart: 250, tall: 40, across: 17, depth: 0.8 });
  const front = rings(roll, wide, high, free, { apart: 150, tall: 31, across: 11, depth: 0.03 });
  const groups = [...back, ...front];
  return { cells: groups.flat(), sizes: groups.map((it) => it.length), takes: (n) => [n, n] };
};

/** What to draw of it. */
export const paint = (scope, { cells }) => {
  const near = cells.flatMap(({ foot, up, narrow, width, tall, depth, seed }, n) => (depth < BEHIND ? [...foot, ...up, narrow, width, tall, n, depth, seed] : []));
  const behind = cells.flatMap(({ x, y, width, tall, depth }, n) => (depth < BEHIND ? [] : [{ x, y, long: width * 0.8, n, radius: tall * 0.13, depth, dye: 2 }]));
  return { film: scope.film(cells.length), sharp: [scope.squares(CELL, near, [4, 4, 2])], soft: [scope.spots(behind)], mist: 0.42 };
};
