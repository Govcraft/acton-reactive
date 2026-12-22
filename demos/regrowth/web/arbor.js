// Grows the fibres of a few nerve cells through the skin. They fill it as
// real ones do: each grows to where nobody is yet, so they fork often and
// keep away from each other.

import { dice } from "./plane.js";

const { PI, cos, sin, hypot, min, max, sqrt, floor } = Math;

/** The length of a segment, in the units of the field. */
export const STEP = 6.6;

/** A direction that turns gently from place to place. */
const drift = (x, y, seed) => PI * (sin(x * 0.011 + seed) + sin(y * 0.013 + seed * 2.3) + sin((x + y) * 0.007 + seed * 4.1));

/** Fills a field with fibres from these cell bodies. Gives nodes, each
 * after the one it grew from: { x, y, from, root }. */
const fill = (roll, bodies, apart, free, wide, high) => {
  // Places that no fibre has reached.
  const goals = [];
  const tries = (wide * high * 9) / (apart * apart);
  const size = apart * 0.62;
  const taken = new Map();
  for (let n = 0; n < tries; n += 1) {
    const [x, y] = [roll() * wide, roll() * high];
    const [i, j] = [floor(x / size), floor(y / size)];
    let clear = free(x, y);
    for (let a = -1; clear && a <= 1; a += 1) for (let b = -1; b <= 1; b += 1) {
      const other = taken.get((i + a) * 4096 + j + b);
      if (other && hypot(other.x - x, other.y - y) < size) clear = false;
    }
    if (!clear) continue;
    const goal = { x, y, near: -1, far: Infinity };
    taken.set(i * 4096 + j, goal);
    goals.push(goal);
  }

  const nodes = [];
  const add = (x, y, from, root, bears) => {
    const nth = nodes.push({ x, y, from, root, bears, tries: 0 }) - 1;
    return nth;
  };
  const meet = (nth) => {
    const { x, y, bears } = nodes[nth];
    if (!bears) return;
    for (const goal of goals) {
      const far = hypot(goal.x - x, goal.y - y);
      if (far < goal.far) [goal.near, goal.far] = [nth, far];
    }
  };
  bodies.forEach(({ x, y, turn, radius }, root) => {
    // Each has one fibre, which leaves it before it first forks.
    let from = -1;
    for (let n = 0; n < 7; n += 1) {
      const far = radius * 0.8 + n * STEP;
      from = add(x + cos(turn) * far, y + sin(turn) * far, from, root, n > 4);
      meet(from);
    }
  });
  const reached = apart * 0.42;
  for (let round = 0; round < 900; round += 1) {
    const pull = new Map();
    for (let n = goals.length - 1; n >= 0; n -= 1) {
      const goal = goals[n];
      if (goal.far < reached) {
        goals[n] = goals[goals.length - 1];
        goals.pop();
        continue;
      }
      const { x, y } = nodes[goal.near];
      const sum = pull.get(goal.near) ?? [0, 0];
      sum[0] += (goal.x - x) / goal.far;
      sum[1] += (goal.y - y) / goal.far;
      pull.set(goal.near, sum);
    }
    if (pull.size === 0) break;
    for (const [nth, [px, py]] of pull) {
      const node = nodes[nth];
      // One that is pulled to and fro gives up.
      node.tries += 1;
      if (node.tries > 3) {
        for (const goal of goals) if (goal.near === nth) goal.far = 0;
        continue;
      }
      const before = nodes[node.from] ?? node;
      const [bx, by] = [(node.x - before.x) / STEP, (node.y - before.y) / STEP];
      const long = hypot(px, py) || 1;
      const turn = drift(node.x, node.y, node.root * 1.7);
      let [dx, dy] = [px / long + bx * 0.55 + cos(turn) * 0.42, py / long + by * 0.55 + sin(turn) * 0.42];
      const all = hypot(dx, dy) || 1;
      const [x, y] = [node.x + (dx / all) * STEP, node.y + (dy / all) * STEP];
      if (free(x, y)) meet(add(x, y, nth, node.root, true));
    }
  }
  return nodes;
};

/** Some nerve cells for a field of this size. `free` tells whether fibres
 * may go somewhere. */
export const arbor = (wide, high, free) => {
  const roll = dice(7);
  const tall = high > wide;
  // The bodies lie together, as they do beside the brain, and their fibres
  // spread from there. Those further back are out of focus.
  const at = (u, v) => (tall ? [wide * (0.2 + 0.6 * v), high * (0.1 + u * 0.8)] : [wide * u, high * v]);
  const place = ([x, y], turn, depth, hue, radius) => ({ x, y, turn: tall ? PI / 2 - turn : turn, depth, hue, radius });
  const layers = [
    { apart: 62, bodies: [place(at(0.3, 0.2), 0.5, 1, 3, 15), place(at(0.08, 0.34), 0.3, 0.86, 4, 14)] },
    {
      apart: 43,
      bodies: [
        place(at(0.27, 0.33), -0.35, 0.05, 0, 17),
        place(at(0.33, 0.46), 0.05, -0.08, 1, 18),
        place(at(0.275, 0.54), 0.45, 0.12, 2, 17),
        place(at(0.17, 0.24), 3.7, -0.05, 2, 15),
        place(at(0.14, 0.44), 2.9, 0.02, 1, 15),
      ],
    },
  ];

  // Where one would be in the way, it moves to a place nearby that is free,
  // rather beside the text than above it on a wide screen.
  const [aside, up] = tall ? [0.4, 1] : [1, 0.4];
  const set = [];
  for (const body of layers.flatMap((it) => it.bodies)) {
    const [x0, y0] = [body.x, body.y];
    const room = body.radius + 8;
    const fits = (x, y) =>
      x > room && x < wide - room && y > room && y < high - room &&
      [-room, room].every((dx) => [-room, room].every((dy) => free(x + dx, y + dy))) &&
      set.every((it) => hypot(it.x - x, it.y - y) > 2.6 * room);
    for (let far = 0; far < wide + high && !fits(body.x, body.y); far += 0.5) {
      [body.x, body.y] = [x0 + far * aside * cos(far * 2.4), y0 + far * up * sin(far * 2.4)];
    }
    set.push(body);
  }

  const bodies = [];
  const fibres = { segments: [], branches: [] };
  const cells = [];
  for (const layer of layers) {
    const nodes = fill(roll, layer.bodies, layer.apart, free, wide, high);
    const next = nodes.map(() => []);
    nodes.forEach(({ from }, nth) => from >= 0 && next[from].push(nth));
    // How far it goes on from each node, and how many tips there are.
    const deep = new Int32Array(nodes.length);
    const tips = new Int32Array(nodes.length);
    for (let nth = nodes.length - 1; nth >= 0; nth -= 1) {
      next[nth] = next[nth].filter((it) => deep[it] >= 5 || next[nth].length === 1);
      deep[nth] = 1 + max(0, ...next[nth].map((it) => deep[it]));
      tips[nth] = max(1, next[nth].reduce((sum, it) => sum + tips[it], 0));
    }
    // Fibres bend, they have no corners.
    for (let round = 0; round < 3; round += 1) {
      const old = nodes.map(({ x, y }) => [x, y]);
      nodes.forEach((node, nth) => {
        if (node.from < 0 || next[nth].length === 0) return;
        const after = next[nth].reduce((a, b) => (deep[a] >= deep[b] ? a : b));
        node.x = old[nth][0] * 0.5 + (old[node.from][0] + old[after][0]) * 0.25;
        node.y = old[nth][1] * 0.5 + (old[node.from][1] + old[after][1]) * 0.25;
      });
    }
    layer.bodies.forEach((body, root) => {
      const first = cells.length;
      const stretch = (start, before, walked) => {
        let [nth, segments] = [start, 0];
        const mine = fibres.segments.length;
        fibres.segments.push(0);
        fibres.branches.push(0);
        for (;;) {
          const { x, y, from } = nodes[nth];
          const depth = body.depth + 0.22 * sin(x * 0.006 + root * 2) * cos(y * 0.007 + root);
          walked += hypot(x - nodes[from].x, y - nodes[from].y);
          cells.push({
            x, y, x0: nodes[from].x, y0: nodes[from].y, before, walked, depth,
            radius: min(3.1, 0.95 + 0.27 * sqrt(tips[nth])),
            body: bodies.length, stretch: mine,
          });
          before = cells.length - 1;
          segments += 1;
          if (next[nth].length !== 1) break;
          [nth] = next[nth];
        }
        fibres.segments[mine] = segments;
        fibres.branches[mine] = next[nth].length;
        for (const it of next[nth]) stretch(it, before, walked);
      };
      const start = nodes.findIndex((node) => node.root === root);
      stretch(next[start][0], -1, 0);
      bodies.push({ ...body, first, last: cells.length });
    });
  }
  // The last segment that lives from each one. They come in order.
  const until = cells.map((_, n) => n);
  for (let n = cells.length - 1; n >= 0; n -= 1) {
    const { before } = cells[n];
    if (before >= 0) until[before] = max(until[before], until[n]);
  }
  return { bodies, fibres, cells, takes: (n) => [n, until[n]] };
};
