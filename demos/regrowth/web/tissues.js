// What the three tissues look like. A part is drawn from how far its actor
// has grown, 0 to 1, or not at all while there is no actor.
//
// Every tissue is drawn in a circle of radius 100 around the origin.

const PARTS = 8;
const { PI, cos, sin, hypot, min, max } = Math;

// The same numbers every time, so that no cell changes its looks.
const dice = (seed) => () => {
  seed = (seed * 1664525 + 1013904223) >>> 0;
  return seed / 2 ** 32;
};

/** A closed curve through the middles of the sides of a polygon. */
const smooth = (points) => {
  const path = new Path2D();
  const middle = (a, b) => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
  path.moveTo(...middle(points.at(-1), points[0]));
  points.forEach((point, i) => path.quadraticCurveTo(...point, ...middle(point, points[(i + 1) % points.length])));
  path.closePath();
  return path;
};

/** Points along the sides of a polygon, so that its corners stay corners. */
const sides = (corners, each) =>
  corners.flatMap(([x, y], i) => {
    const [u, v] = corners[(i + 1) % corners.length];
    return Array.from({ length: each }, (_, n) => [x + ((u - x) * n) / each, y + ((v - y) * n) / each]);
  });

/** A membrane is never quite still. */
const alive = (points, seed, time, size) =>
  points.map(([x, y], i) => [
    x + size * sin(time * 0.9 + seed * 7 + i * 1.9),
    y + size * cos(time * 0.7 + seed * 5 + i * 2.3),
  ]);

const speckles = (seed, count) => {
  const roll = dice(seed * 7919 + 17);
  return Array.from({ length: count }, () => {
    const [far, turn] = [Math.sqrt(roll()) * 0.8, roll() * 2 * PI];
    return [far * cos(turn), far * sin(turn), 0.09 + roll() * 0.13];
  });
};

const CHROMATIN = Array.from({ length: PARTS }, (_, i) => speckles(i + 1, 13));

const drawNucleus = (c, [x, y], wide, high, turn, part, stain) => {
  c.save();
  c.translate(x, y);
  c.rotate(turn);
  c.scale(wide, high);
  c.beginPath();
  c.arc(0, 0, 1, 0, 2 * PI);
  c.fillStyle = stain;
  c.fill();
  c.fillStyle = "rgb(35 14 78 / 0.42)";
  for (const [u, v, r] of CHROMATIN[part]) {
    c.beginPath();
    c.arc(u, v, r, 0, 2 * PI);
    c.fill();
  }
  c.restore();
};

// The lining: tall cells side by side on a fold of the gut.
const FOLD = { x: 0, y: 92, base: 82, top: 146, from: -0.7 * PI, to: -0.3 * PI };

const lining = {
  parts(grown, time, still) {
    const step = (FOLD.to - FOLD.from) / PARTS;
    return grown.map((g, i) => {
      if (g === null) return null;
      const at = FOLD.from + (i + 0.5) * step;
      const half = step * (0.24 + 0.25 * g);
      const top = FOLD.base + (FOLD.top - FOLD.base) * (0.3 + 0.7 * g);
      const on = (r, a) => [FOLD.x + r * cos(a), FOLD.y + r * sin(a)];
      const corners = [on(FOLD.base, at - half), on(top, at - half), on(top + 3, at), on(top, at + half), on(FOLD.base, at + half)];
      const points = alive(sides(corners, 5), i, time, still ? 0 : 0.35);
      const deep = FOLD.base + (top - FOLD.base) * 0.33;
      return {
        path: smooth(points),
        at: on((FOLD.base + top) / 2, at),
        label: on(FOLD.base + (top - FOLD.base) * 0.72, at),
        heart: on(deep, at),
        turn: at,
        size: [5 + 5.5 * g, 4 + 2.6 * g],
        brush: [on(top + 0.6, at - half * 0.94), on(top + 3.6, at), on(top + 0.6, at + half * 0.94)],
      };
    });
  },
  under(c) {
    // The tissue below, which carries the lining.
    c.beginPath();
    c.arc(FOLD.x, FOLD.y, FOLD.base - 1, 0, 2 * PI);
    c.fillStyle = "#f7dbe6";
    c.fill();
    c.lineWidth = 1.6;
    c.strokeStyle = "#cf7ba0";
    c.stroke();
  },
  body: ["#f6cfde", "#e795b7"],
  edge: "#a83a70",
  inside(c, part, i) {
    drawNucleus(c, part.heart, ...part.size, part.turn, i, "#6a45a3");
    const [a, b, d] = part.brush;
    c.beginPath();
    c.moveTo(...a);
    c.quadraticCurveTo(...b, ...d);
    c.lineWidth = 3.4;
    c.strokeStyle = "#a83a70";
    c.stroke();
  },
  ink: "#3a1450",
};

// The germ cells: each division left the two halves joined, so eight cells
// hang together by seven bridges.
const CYST = [
  [24, 4], [-20, -2], [37, -42], [-54, -31], [9, 51], [-40, 42], [66, 15], [-13, -53],
];
const BRIDGES = [[0, 1], [0, 2], [1, 3], [0, 4], [1, 5], [2, 6], [3, 7]];

const cyst = {
  parts(grown, time, still) {
    return grown.map((g, i) => {
      if (g === null) return null;
      const [x, y] = CYST[i];
      const r = 25 * (0.42 + 0.58 * g);
      const points = Array.from({ length: 14 }, (_, n) => {
        const a = (n / 14) * 2 * PI;
        const uneven = 1 + 0.045 * sin(a * 3 + i * 2.1) + 0.03 * sin(a * 2 + i);
        return [x + r * uneven * cos(a), y + r * uneven * sin(a)];
      });
      return {
        path: smooth(alive(points, i, time, still ? 0 : 0.55)),
        at: [x, y],
        label: [x, y],
        size: [r * 0.6, r * 0.57],
        turn: i,
      };
    });
  },
  under(c, parts) {
    // The envelope around the group.
    if (!parts.some(Boolean)) return;
    c.beginPath();
    c.ellipse(4, 0, 92, 84, 0.1, 0, 2 * PI);
    c.fillStyle = "#f4e6f3";
    c.fill();
    c.lineWidth = 1.4;
    c.strokeStyle = "#b99bc9";
    c.stroke();
  },
  body: ["#ecd8ee", "#cfa6d6"],
  edge: "#7d4a9a",
  inside(c, part, i) {
    drawNucleus(c, part.at, ...part.size, part.turn, i, "#6a45a3");
  },
  over(c, parts) {
    c.lineCap = "round";
    for (const [a, b] of BRIDGES) {
      if (!parts[a] || !parts[b]) continue;
      const [[x, y], [u, v]] = [parts[a].at, parts[b].at];
      const [long, dx, dy] = [hypot(u - x, v - y), u - x, v - y];
      const [from, to] = [parts[a].size[0] / long + 0.02, 1 - parts[b].size[0] / long - 0.02];
      c.beginPath();
      c.moveTo(x + dx * from, y + dy * from);
      c.lineTo(x + dx * to, y + dy * to);
      c.lineWidth = 4.6;
      c.strokeStyle = "#d02a6b";
      c.stroke();
    }
  },
  ink: "#fff",
};

// The arm, from the shoulder to the fingers. Each part begins where the one
// before it ends, however far that one has grown.
const ARM = [
  // long, turn, width at its end, bones
  [24, -0.6, 31, 1],
  [22, -0.6, 25, 1],
  [17, -0.12, 27, 0],
  [21, 0.42, 22, 2],
  [19, 0.42, 18, 2],
  [12, 0.36, 20, 0],
  [18, 0.3, 30, 4],
  [40, 0.26, 0, 4],
];
const SHOULDER = [-78, 34];
const BROAD = 36;
const FINGERS = [-0.62, -0.2, 0.2, 0.6];

const arm = {
  parts(grown) {
    let [x, y] = SHOULDER;
    let wide = BROAD;
    return grown.map((g, i) => {
      if (g === null) return null;
      const [long, turn, end, bones] = ARM[i];
      const reach = long * (0.13 + 0.87 * g);
      const [dx, dy] = [cos(turn), sin(turn)];
      const on = (along, across) => [x + dx * along - dy * across, y + dy * along + dx * across];
      const last = end * (0.72 + 0.28 * g);
      const [from, to] = [wide / 2, last / 2];
      const rods = [];
      let path = new Path2D();
      if (i === PARTS - 1) {
        // Four fingers, as a salamander has.
        FINGERS.forEach((spread, n) => {
          const root = on(-1.5, (n - 1.5) * 7.2);
          const size = reach * [0.72, 1, 0.94, 0.66][n];
          const [fx, fy] = [cos(turn + spread * g), sin(turn + spread * g)];
          const tip = [root[0] + fx * size, root[1] + fy * size];
          const nail = (r) => [-fy * r, fx * r];
          const [[a, b], [p, q]] = [nail(4.6), nail(3.2)];
          const finger = [
            [root[0] - a, root[1] - b], [(root[0] + tip[0]) / 2 - a, (root[1] + tip[1]) / 2 - b], [tip[0] - p, tip[1] - q],
            [tip[0] + fx * 3, tip[1] + fy * 3],
            [tip[0] + p, tip[1] + q], [(root[0] + tip[0]) / 2 + a, (root[1] + tip[1]) / 2 + b], [root[0] + a, root[1] + b],
          ];
          path.addPath(smooth(finger));
          rods.push([[root[0] + fx * 3, root[1] + fy * 3], [tip[0] - fx, tip[1] - fy], 2.4]);
        });
      } else {
        const swell = i === 0 ? 0 : 1;
        path = smooth(sides([on(-0.8, -from), on(reach / 2, -(from + to) / 2 - swell), on(reach + 0.8, -to), on(reach + 0.8, to), on(reach / 2, (from + to) / 2 + swell), on(-0.8, from)], 4));
        const spread = bones === 4 ? 6.4 : 6.2;
        for (let n = 0; n < bones; n += 1) {
          const across = (n - (bones - 1) / 2) * spread;
          rods.push([on(1.5, across * (from / 13)), on(reach - 1.5, across * (bones === 4 ? 1.08 : to / 11)), bones === 1 ? 7 : bones === 2 ? 4.4 : 2.8]);
        }
      }
      if (bones === 0) rods.push([on(reach * 0.35, -to * 0.35), on(reach * 0.35, to * 0.35), 6], [on(reach * 0.72, 0), on(reach * 0.73, 0), 5.4]);
      const at = on(reach / 2, 0);
      const label = i === PARTS - 1 ? on(reach * 0.5, -31) : on(reach / 2, -(max(from, to) + 7));
      [x, y] = on(reach, 0);
      wide = last;
      return { path, at, label, rods, faint: g, clear: max(0, 2 * g - 1) };
    });
  },
  under(c) {
    // The side of the body, which is not hurt here.
    c.beginPath();
    c.ellipse(-110, 46, 46, 70, 0.1, 0, 2 * PI);
    c.fillStyle = "#efc3ca";
    c.fill();
    c.lineWidth = 1.4;
    c.strokeStyle = "#b7707f";
    c.stroke();
  },
  body: ["#f8d9da", "#eeb6bd"],
  edge: "#b7707f",
  inside(c, part) {
    c.lineCap = "round";
    // Cartilage takes up its blue as it hardens.
    c.strokeStyle = `rgb(47 111 153 / ${0.25 + 0.65 * part.faint})`;
    for (const [from, to, wide] of part.rods) {
      c.beginPath();
      c.moveTo(...from);
      c.lineTo(...to);
      c.lineWidth = wide;
      c.stroke();
    }
  },
  ink: "#2b1a4a",
};

export const TISSUES = [lining, cyst, arm];

/** Fine grain, as stained tissue has. */
export const grain = () => {
  const sheet = new OffscreenCanvas(256, 256);
  const c = sheet.getContext("2d");
  const roll = dice(41);
  for (let n = 0; n < 2600; n += 1) {
    c.fillStyle = roll() < 0.6 ? `rgb(120 20 80 / ${0.05 + roll() * 0.12})` : `rgb(255 255 255 / ${0.1 + roll() * 0.25})`;
    c.beginPath();
    c.arc(roll() * 256, roll() * 256, 0.5 + roll() * 1.6, 0, 2 * PI);
    c.fill();
  }
  return sheet;
};

/** One part, as far as it has taken up the stain. */
export const drawPart = (c, look, part, i, { over, grown, texture }) => {
  const [x, y] = part.at;
  const shade = c.createRadialGradient(x, y, 2, x, y, 34);
  shade.addColorStop(0, look.body[0]);
  shade.addColorStop(1, look.body[1]);
  c.fillStyle = shade;
  c.fill(part.path);
  c.fillStyle = texture;
  c.fill(part.path);
  // New tissue is pale.
  c.fillStyle = `rgb(255 253 254 / ${0.55 * (1 - grown)})`;
  c.fill(part.path);
  c.save();
  c.clip(part.path);
  look.inside(c, part, i);
  c.restore();
  c.lineJoin = "round";
  c.lineWidth = over ? 2.6 : 1.1;
  c.strokeStyle = over ? "#2b1a4a" : look.edge;
  c.stroke(part.path);
};

/** A part whose actor has stopped, `since` seconds ago. The one that was
 * hurt condenses and breaks up. The others fade as they are. */
export const drawGhost = (c, look, ghost, since, still) => {
  const { part, i, hurt } = ghost;
  const [x, y] = part.at;
  const gone = min(1, since / (hurt ? 1.5 : 1));
  if (gone >= 1) return false;
  c.save();
  c.globalAlpha = (1 - gone) ** (hurt ? 0.8 : 1.4);
  if (!still) {
    c.translate(x, y + (hurt ? -6 : 14) * gone * gone);
    c.scale(1 - 0.45 * gone, 1 - 0.45 * gone);
    c.translate(-x, -y);
  }
  c.fillStyle = hurt ? "#c22d6c" : look.body[1];
  c.fill(part.path);
  c.save();
  c.clip(part.path);
  look.inside(c, part, i);
  c.restore();
  c.lineWidth = 1.2;
  c.strokeStyle = hurt ? "#6d0f3a" : look.edge;
  c.stroke(part.path);
  c.restore();
  if (hurt && !still) {
    c.globalAlpha = (1 - gone) ** 0.7;
    c.fillStyle = "#c22d6c";
    for (let n = 0; n < 9; n += 1) {
      const turn = n * 2.4 + i;
      const far = 7 + 27 * (1 - (1 - gone) ** 2) * (0.6 + 0.4 * sin(n * 5));
      c.beginPath();
      c.arc(x + far * cos(turn), y + far * sin(turn), (2.4 + 1.5 * sin(n * 3)) * (1 - 0.5 * gone), 0, 2 * PI);
      c.fill();
    }
    c.globalAlpha = 1;
  }
  return true;
};
