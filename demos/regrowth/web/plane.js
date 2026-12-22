// Divides a plane among points, as cells that lie side by side do.

const { PI, cos, sin, hypot } = Math;

// The same numbers every time, so that a window of one
// size always shows the same tissue.
export const dice = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
};

/** What is left of a polygon on the side of `p` where it is nearer to `p`
 * than to `q`, less a `gap`. */
export const cut = (shape, p, q, gap = 0) => {
  const [nx, ny] = [q[0] - p[0], q[1] - p[1]];
  const long = hypot(nx, ny);
  const limit = (nx * (p[0] + q[0]) + ny * (p[1] + q[1])) / 2 - gap * long;
  return clip(shape, nx, ny, limit);
};

const clip = (shape, nx, ny, limit) => {
  const left = [];
  shape.forEach((a, i) => {
    const b = shape[(i + 1) % shape.length];
    const [da, db] = [nx * a[0] + ny * a[1] - limit, nx * b[0] + ny * b[1] - limit];
    if (da <= 0) left.push(a);
    if (da < 0 !== db < 0 && da !== db) {
      const t = da / (da - db);
      left.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
  });
  return left;
};

/** The same shape with its corners cut off, `times` over. Each time that
 * takes this `part` of every side at both ends. */
export const rounded = (shape, times, part = 0.25) => {
  for (let n = 0; n < times; n += 1)
    shape = shape.flatMap(([x, y], i) => {
      const [u, v] = shape[(i + 1) % shape.length];
      return [[x + (u - x) * part, y + (v - y) * part], [u - (u - x) * part, v - (v - y) * part]];
    });
  return shape;
};

export const middle = (shape) => {
  let [x, y, area] = [0, 0, 0];
  shape.forEach((a, i) => {
    const b = shape[(i + 1) % shape.length];
    const cross = a[0] * b[1] - b[0] * a[1];
    area += cross;
    x += (a[0] + b[0]) * cross;
    y += (a[1] + b[1]) * cross;
  });
  return area === 0 ? shape[0] : [x / (3 * area), y / (3 * area)];
};

const round_ = (at, r, corners = 14) =>
  Array.from({ length: corners }, (_, n) => [at[0] + r * cos((n / corners) * 2 * PI), at[1] + r * sin((n / corners) * 2 * PI)]);

/** The room each point has among the others, at most `r` around it. */
export const rooms = (points, r, bounds, gap = 0) => {
  const size = 2 * r;
  const grid = new Map();
  const key = ([x, y]) => Math.floor(x / size) * 4096 + Math.floor(y / size);
  points.forEach((p) => grid.set(key(p), [...(grid.get(key(p)) ?? []), p]));
  return points.map((p) => {
    let shape = bounds ? bounds(p) : round_(p, r);
    const near = [];
    for (let i = -1; i <= 1; i += 1) for (let j = -1; j <= 1; j += 1) near.push(...(grid.get(key([p[0] + i * size, p[1] + j * size])) ?? []));
    for (const q of near) if (q !== p && hypot(q[0] - p[0], q[1] - p[1]) < 2 * size) shape = cut(shape, p, q, gap);
    return shape;
  });
};

/** Moves points to the middle of their rooms until they lie evenly. */
export const settle = (points, times, room) => {
  for (let n = 0; n < times; n += 1) points = room(points).map((shape, i) => (shape.length > 2 ? middle(shape) : points[i]));
  return points;
};

/** Points about `apart` from each other wherever `inside` says so. */
export const scatter = (roll, apart, wide, high, inside) => {
  const points = [];
  const step = apart * 0.866;
  for (let j = -1; j * step < high + apart; j += 1)
    for (let i = -1; i * apart < wide + apart; i += 1) {
      const p = [(i + (j % 2 ? 0.5 : 0)) * apart + (roll() - 0.5) * apart * 0.55, j * step + (roll() - 0.5) * apart * 0.55];
      if (inside(...p)) points.push(p);
    }
  return points;
};
