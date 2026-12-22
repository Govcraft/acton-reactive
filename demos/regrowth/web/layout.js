// Where the cells of the three tissues lie. Each tissue fills a field of
// WIDE by HIGH, and gives its cells group by group, in the order in which
// their supervisor starts them.
//
// A cell is { at, shape, heart, kind }: its middle, the corners around it,
// its nucleus { at, wide, high, turn } and what it is made of.

export const WIDE = 420;
export const HIGH = 500;

export const KINDS = { lining: 0, germ: 1, flesh: 2, skin: 3, cartilage: 4, core: 5, cyst: 6, body: 7 };

const { PI, cos, sin, hypot, min, max, atan2, round } = Math;

// The same numbers every time, so that the tissues always look the same.
const dice = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
};

/** What is left of a polygon on the side of `p` where it is nearer to `p`
 * than to `q`, less a `gap`. */
const cut = (shape, p, q, gap = 0) => {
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

/** The same shape with its corners cut off, `times` over. */
const rounded = (shape, times) => {
  for (let n = 0; n < times; n += 1)
    shape = shape.flatMap(([x, y], i) => {
      const [u, v] = shape[(i + 1) % shape.length];
      return [[x + (u - x) / 4, y + (v - y) / 4], [x + ((u - x) * 3) / 4, y + ((v - y) * 3) / 4]];
    });
  return shape;
};

const middle = (shape) => {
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
const rooms = (points, r, bounds, gap = 0) => {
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
const settle = (points, times, room) => {
  for (let n = 0; n < times; n += 1) points = room(points).map((shape, i) => (shape.length > 2 ? middle(shape) : points[i]));
  return points;
};

// A slide shows only a piece of the tissue, so it goes on beyond the edge.
const BEYOND = 16;
const frame = (r) => (p) => {
  const [left, right] = [max(-BEYOND, p[0] - r), min(WIDE + BEYOND, p[0] + r)];
  const [top, bottom] = [max(-BEYOND, p[1] - r), min(HIGH + BEYOND, p[1] + r)];
  return [[left, top], [right, top], [right, bottom], [left, bottom]];
};
const within = (edge) => ([x, y]) => x > edge && x < WIDE - edge && y > edge && y < HIGH - edge;

/** Points about `apart` from each other wherever `inside` says so. */
const scatter = (roll, apart, inside) => {
  const points = [];
  const step = apart * 0.866;
  for (let j = -2; j * step < HIGH + 2 * apart; j += 1)
    for (let i = -2; i * apart < WIDE + 2 * apart; i += 1) {
      const p = [(i + (j % 2 ? 0.5 : 0)) * apart + (roll() - 0.5) * apart * 0.55, j * step + (roll() - 0.5) * apart * 0.55];
      if (inside(p)) points.push(p);
    }
  return points;
};

// The gut, cut across its villi. Each is a ring of tall cells around a core.
const gut = () => {
  const roll = dice(11);
  const apart = 68;
  const inside = within(8);
  const box = frame(60);
  const middles = settle(scatter(roll, apart, inside), 6, (points) => rooms(points, 60, box));
  const under = [];
  const groups = rooms(middles, 60, box, 2.2).map((room, nth) => {
    const at = middle(room);
    // How far the room reaches in each direction, evened out.
    const reach = (turn) => {
      const [dx, dy] = [cos(turn), sin(turn)];
      let far = 80;
      room.forEach((a, i) => {
        const b = room[(i + 1) % room.length];
        const [ex, ey] = [b[0] - a[0], b[1] - a[1]];
        const cross = dx * ey - dy * ex;
        if (Math.abs(cross) < 1e-9) return;
        const t = ((a[0] - at[0]) * ey - (a[1] - at[1]) * ex) / cross;
        if (t > 0) far = min(far, t);
      });
      return far;
    };
    const even = (turn) => {
      let sum = 0;
      for (let k = -4; k <= 4; k += 1) sum += min(reach(turn + k * 0.13), 40);
      return min(sum / 9, reach(turn) * 0.99);
    };
    const outer = Array.from({ length: 72 }, (_, n) => even((n / 72) * 2 * PI));
    const at_ = (turn) => outer[((round((turn / (2 * PI)) * 72) % 72) + 72) % 72];
    const around = outer.reduce((sum, r) => sum + r, 0) * ((2 * PI) / 72);
    const cells = max(12, round(around / 6.1));
    const tall = 13.5;
    const [first, wave] = [roll() * 2 * PI, roll() * 9];
    const on = (turn, r) => [at[0] + r * cos(turn), at[1] + r * sin(turn)];
    under.push({ shape: Array.from({ length: 36 }, (_, n) => on((n / 36) * 2 * PI, at_((n / 36) * 2 * PI) - tall + 0.6)), at, kind: KINDS.core });
    return Array.from({ length: cells }, (_, n) => {
      const [a, b] = [first + (n / cells) * 2 * PI, first + ((n + 1) / cells) * 2 * PI];
      const c = (a + b) / 2;
      const [ra, rb, rc] = [at_(a), at_(b), at_(c) + 0.5];
      const shape = [on(a, ra - tall), on(a, ra - tall / 2), on(a, ra), on(c, rc), on(b, rb), on(b, rb - tall / 2), on(b, rb - tall)];
      const deep = tall * (0.7 + 0.07 * sin(n * 2.7 + wave));
      return { at: on(c, rc - tall / 2), shape, kind: KINDS.lining, heart: { at: on(c, rc - deep), wide: 3, high: 1.75, turn: c } };
    });
  });
  return { groups, under, bridges: [] };
};

// Germ cells: groups of sixteen in an envelope, joined by bridges since each
// came from one cell.
const testis = () => {
  const roll = dice(29);
  const inside = within(-4);
  const box = frame(40);
  const middles = settle(scatter(roll, 47, inside), 4, (points) => rooms(points, 40, box));
  const under = [];
  const bridges = [];
  const groups = rooms(middles, 40, box, 0.5).map((full, nth) => {
    const room = rounded(full, 3);
    const at = middle(room);
    under.push({ shape: room, at, kind: KINDS.cyst });
    const inner = room.map(([x, y]) => [x + (at[0] - x) * 0.06, y + (at[1] - y) * 0.06]);
    const start = Array.from({ length: 16 }, (_, n) => {
      const [turn, far] = [n * 2.4 + nth, 4.6 * Math.sqrt(n + 0.4)];
      return [at[0] + far * cos(turn) * 0.9, at[1] + far * sin(turn) * 0.9];
    });
    const room16 = (points) => points.map((p) => points.reduce((shape, q) => (q === p || shape.length < 3 ? shape : cut(shape, p, q)), inner));
    const points = settle(start, 9, room16);
    // The nearest cell that is already joined, as a tree.
    const joined = [0];
    while (joined.length < points.length) {
      let best = [Infinity];
      for (const a of joined) points.forEach((q, b) => {
        const far = hypot(q[0] - points[a][0], q[1] - points[a][1]);
        if (!joined.includes(b) && far < best[0]) best = [far, a, b];
      });
      joined.push(best[2]);
      bridges.push([nth, best[1], best[2]]);
    }
    return room16(points).map((shape, n) => ({ at: points[n], shape, kind: KINDS.germ, heart: { at: points[n], wide: 3.15, high: 2.9, turn: n } }));
  });
  return { groups, under, bridges };
};

// The arm, hanging from the shoulder at the top.
const BONES = {
  arm: [[[212, -40], [168, 96], [152, 158], 13], [[142, 178], [166, 250], [198, 322], 8], [[172, 174], [200, 246], [230, 314], 7]],
};
const AXIS = [[222, -50, 74], [170, 90, 60], [156, 166, 52], [186, 250, 46], [220, 330, 38], [238, 372, 50], [246, 396, 50]];
const ROOTS = [[202, 392], [230, 406], [262, 404], [284, 386]];
const TIPS = [[138, 458], [212, 482], [296, 478], [356, 430]];
const THICK = 17;

const along = (p, a, b) => {
  const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
  const t = max(0, min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)));
  return [hypot(p[0] - a[0] - dx * t, p[1] - a[1] - dy * t), t, hypot(dx, dy)];
};

const arm = () => {
  const roll = dice(53);
  // How far a point is inside the arm, and how far along it.
  const trunk = (p) => {
    let [best, walked] = [[-Infinity, 0], 0];
    for (let i = 0; i + 1 < AXIS.length; i += 1) {
      const [far, t, long] = along(p, AXIS[i], AXIS[i + 1]);
      const thick = AXIS[i][2] + (AXIS[i + 1][2] - AXIS[i][2]) * t;
      if (thick - far > best[0]) best = [thick - far, walked + t * long];
      walked += long;
    }
    return best;
  };
  const finger = (p, n) => {
    const [far, t, long] = along(p, ROOTS[n], TIPS[n]);
    return [THICK * (1 - 0.18 * t) - far, t * long];
  };
  // Which part a point belongs to: -1 the arm, 0 to 3 a finger.
  const place = (p) => {
    const [deep, far] = trunk(p);
    if (deep > 0) return { part: -1, deep, far };
    const own = ROOTS.map((_, n) => finger(p, n));
    const part = own.reduce((best, it, n) => (it[0] > own[best][0] ? n : best), 0);
    return { part, deep: own[part][0], far: own[part][1] };
  };
  const apart = 7.6;
  const inside = (p) => p[1] > -6 && place(p).deep > 2.4;
  const spread = (points) => rooms(points, apart * 0.78);
  let points = scatter(roll, apart, inside);
  for (let n = 0; n < 4; n += 1) points = spread(points).map((shape, i) => {
    const to = middle(shape);
    return inside(to) ? to : points[i];
  });
  const shapes = spread(points);
  const bone = (p, { part, far }) => {
    if (part >= 0) {
      const joint = Math.abs(far - 38) < 3.5;
      const [off] = along(p, ROOTS[part], TIPS[part]);
      return off < 5.4 && !joint && far > 4;
    }
    if (BONES.arm.some(([a, b, c, thick]) => min(along(p, a, b)[0], along(p, b, c)[0]) < thick)) return true;
    if (hypot(p[0] - 222, p[1] - 344) < 9 || hypot(p[0] - 240, p[1] - 340) < 7 || hypot(p[0] - 206, p[1] - 340) < 6) return true;
    return p[1] > 356 && ROOTS.some((root, n) => along(p, root, [222 + (n - 1.5) * 13, 360])[0] < 4.4);
  };
  const cells = points.map((at, i) => {
    const where = place(at);
    const kind = bone(at, where) ? KINDS.cartilage : where.deep < 8 ? KINDS.skin : KINDS.flesh;
    const turn = roll() * PI;
    return { at, shape: shapes[i], kind, part: where.part, far: where.far, heart: { at, wide: kind === KINDS.cartilage ? 1.5 : 2.1, high: 1.45, turn } };
  });
  const groups = [-1, 0, 1, 2, 3].map((part) => cells.filter((it) => it.part === part).sort((a, b) => a.far - b.far));
  return { groups, under: [], bridges: [] };
};

/** All three, with every cell numbered as its actor is. */
export const layout = () => {
  let next = 0;
  return [gut(), testis(), arm()].map(({ groups, under, bridges }) => {
    const first = groups.map((group) => {
      const at = next;
      next += group.length;
      return at;
    });
    return {
      first: first[0],
      sizes: groups.map((group) => group.length),
      starts: first,
      cells: groups.flat(),
      under,
      bridges: bridges.map(([nth, a, b]) => [first[nth] + a, first[nth] + b]),
    };
  });
};
