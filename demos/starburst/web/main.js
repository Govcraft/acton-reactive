// Draws the sky and carries the pointer to the actors. Every star is
// drawn from the way it says it will take until its next report, and from
// nothing else. What pulls on it, when it explodes, which
// cluster takes it in and what is left of it is decided in WebAssembly,
// by the actors themselves.

import init, { Field } from "./pkg/starburst.js";

// How a cluster restarts its stars, in the order the actors number them.
const CARE = [
  { how: "one for one", says: "The cluster starts that star again. The others burn on." },
  { how: "one for all", says: "The whole cluster collapses, and every star in it forms again." },
  { how: "rest for one", says: "Every star that joined the cluster after it forms again with it." },
];
const MOST = 500000;
// How many stars one worker looks after, and how the sky can be divided.
const STARS_A_WORKER = 8500;
// How many stars to start with at most for each core that is free, and for
// each gigabyte the computer has. They fill about a third of it.
const STARS_A_CORE = 25000;
const STARS_A_GIGABYTE = 125000;
// How many to start with at most on a phone or a tablet, which closes a page
// that takes much memory.
const STARS_IN_HAND = 30000;
const GRIDS = [[1, 1], [2, 1], [3, 1], [2, 2], [3, 2], [4, 2], [4, 3], [4, 4]];
// How many words the actors say one thing in.
const WORDS = 7;
// How many stars fill a window, at most and by its size in pixels. A sky of
// more is drawn no smaller, and one of fewer no larger: the window shows as
// much space whatever the number is, and there is more beyond its edges.
const FULL = 12000;
const ROOM = 95;
// How much light a star gains for a moment when it
// takes in one of its own mass, and how quickly that fades again.
const FLARE = 1.6;
const FLARE_MS = 500;

// How long the flash of a supernova takes, how long its gas glows, and
// how long that keeps going the way its star went.
const FLASH_MS = 2600;
const GAS_MS = 30000;
const COAST_MS = 3000;
const FADE_MS = 260;
// How long until a third is left of the glow of a disc that stars have
// left, how many in it at a time make it half as bright as it gets, and how
// far out it reaches, as a share of the square it is drawn on.
const FEAST_MS = 650;
const FEAST = 7;
const DISC = 0.8;
// In how many tiles each way the window is laid out to find the stars there.
const TILES = 40;
// How far from a singularity light is bent visibly, in widths of the ring
// that a star right behind it is drawn out to. That ring grows with the
// root of the mass, and the horizon with the mass itself. The second
// number is how far behind it the sky is, in the unit of every length.
const LENS_REACH = 5;
const LENS_DEPTH = 0.12;
// Supernovae that can be drawn at once, after the stars. A busy sky has
// more than a thousand clouds of gas at a time.
const NOVAE = 2048;
const POINTS = MOST + NOVAE;
// What a star has become, as the actors number it.
const [DWARF, NEUTRON, HOLE, GIANT] = [1, 2, 3, 4];

const $ = (id) => document.getElementById(id);
const canvas = $("lights");
const marks = $("marks");
const notice = $("notice");
const whole = new Intl.NumberFormat("en-US");

// Every star is one point. The shader gives a star a core and a halo in
// the colour of its temperature, and a supernova its flash. The last
// number of its look is the age of a flash, or below zero -1 for a star,
// -2 for a white dwarf and -3 for a neutron star.
const STAR_VERTEX = `
attribute vec2 at;
attribute vec4 look;
uniform vec2 view;
uniform float beyond;
uniform float unit;
uniform float ratio;
uniform float widest;
varying vec4 seen;
void main() {
  seen = look;
  float nova = look.w;
  float size = nova >= 0.0 ? unit * look.z : nova < -1.5 ? max(5.0, unit * look.z) : max(3.0, unit * look.z * (1.5 + 1.9 * max(look.x, 0.0)));
  vec2 clip = (at + beyond) / (view + 2.0 * beyond) * 2.0 - 1.0;
  gl_Position = look.x < 0.0 ? vec4(2.0, 2.0, 0.0, 1.0) : vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = min(widest, size * ratio);
}`;

// The colour of a body that glows by its heat, from 1,000 to 50,000 kelvin.
const TINT = `
vec3 tint(float t) {
  // The colours of glowing bodies, a little stronger than they are, from
  // 2,000 kelvin over 3,700, 5,700, 8,000 and 11,000 to 25,000.
  vec3 c = mix(vec3(0.95, 0.15, 0.05), vec3(1.0, 0.47, 0.18), smoothstep(0.18, 0.34, t));
  c = mix(c, vec3(1.0, 0.84, 0.5), smoothstep(0.34, 0.445, t));
  c = mix(c, vec3(1.0, 0.97, 0.94), smoothstep(0.445, 0.53, t));
  c = mix(c, vec3(0.72, 0.84, 1.0), smoothstep(0.53, 0.62, t));
  return mix(c, vec3(0.42, 0.6, 1.0), smoothstep(0.62, 0.82, t));
}
`;

const STAR_FRAGMENT = `
precision mediump float;
varying vec4 seen;
${TINT}void main() {
  float d = length(gl_PointCoord - 0.5) * 2.0;
  float edge = 1.0 - smoothstep(0.82, 1.0, d);
  vec3 colour;
  if (seen.w >= 0.0) {
    float age = seen.w;
    vec2 p = (gl_PointCoord - 0.5) * 2.0;
    float blaze = exp(-age * 14.0);
    float flash = exp(-d * d * 90.0) * 2.4 + exp(-d * d * 9.0) * 0.5;
    float rays = exp(-abs(p.x) * 70.0 - abs(p.y) * 5.0) + exp(-abs(p.y) * 70.0 - abs(p.x) * 5.0);
    float ember = exp(-d * d * 700.0) * pow(1.0 - age, 2.0);
    colour = (vec3(0.88, 0.94, 1.0) * (flash + rays * 0.8) * blaze + vec3(0.8, 0.9, 1.0) * ember) * seen.x;
  } else if (seen.w < -1.5) {
    float core = exp(-d * d * 26.0);
    float halo = exp(-d * d * 5.0);
    vec3 c = tint(seen.y);
    colour = c * (core * 1.1 + halo * 0.24) * seen.x;
  } else {
    // A star, and from -1 up to 0 a red giant, the closer to 0 the nearer
    // its end. That glows a deep red, with no white in the middle.
    float swell = clamp((seen.w + 1.0) / 0.9, 0.0, 1.0);
    float red = smoothstep(0.0, 0.35, swell);
    float light = seen.x;
    float core = exp(-d * d * 30.0);
    float halo = exp(-d * d * 6.0);
    vec3 c = tint(seen.y);
    // It is never drawn brighter than its colour allows: that would turn
    // it white. Only its very middle is.
    colour = c * min(1.0, halo * 0.3 * light + core * (0.16 + 0.94 * light)) + vec3(1.0) * core * core * core * min(light, 1.0) * 0.4;
    vec3 giant = vec3(0.46, 0.012, 0.01) * exp(-d * d * 8.0) + vec3(0.24, 0.03, 0.012) * exp(-d * d * 30.0);
    colour = mix(colour, giant * min(1.0, 0.5 + 0.5 * light), red);
  }
  colour *= edge;
  gl_FragColor = vec4(colour, max(colour.r, max(colour.g, colour.b)));
}`;

// A singularity is a tilted disc of gas around nothing, the brighter the
// more stars are in that disc. A graphics card draws points only up to a
// size, and a singularity grows with its mass without end, so it is a
// square of its own. A tenth of its side is the width of the dark core.
const HOLE_VERTEX = `
attribute vec2 corner;
attribute vec2 at;
attribute vec2 hole;
uniform vec2 view;
varying vec2 place;
varying float light;
void main() {
  place = corner;
  light = hole.x;
  vec2 clip = (at + corner * hole.y) / view * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
}`;

const HOLE_FRAGMENT = `
precision mediump float;
varying vec2 place;
varying float light;
void main() {
  float d = length(place);
  // The gas is brighter where it turns towards us.
  vec2 q = vec2(place.x * 0.94 + place.y * 0.34, place.y * 0.94 - place.x * 0.34);
  float r = length(vec2(q.x, q.y * 2.6));
  float disc = exp(-pow((r - 0.44) * 4.2, 2.0)) * (0.62 - 0.55 * q.x);
  float lens = exp(-pow((d - 0.22) * 15.0, 2.0)) * 0.55;
  float core = smoothstep(0.195, 0.21, d);
  float edge = 1.0 - smoothstep(0.82, 1.0, d);
  // The more falls in at a time, the hotter it gets.
  vec3 gas = mix(vec3(1.0, 0.36, 0.12), vec3(1.0, 0.94, 0.86), clamp(disc * light * 1.1, 0.0, 1.0));
  vec3 colour = (gas * disc + vec3(1.0, 0.82, 0.6) * lens + vec3(0.5, 0.34, 0.8) * exp(-d * d * 4.0) * 0.12) * light * core * edge;
  // Its middle is black and hides whatever is there.
  gl_FragColor = vec4(colour, max(1.0 - core, max(colour.r, max(colour.g, colour.b))));
}`;

// A singularity bends the light of all that lies behind it. What is behind
// its rim is seen pushed outwards, what is right behind it as a ring, and
// inside that ring everything a second time, small and upside down. The
// middle and the ring are in pixels of the page.
const LENS_VERTEX = `
attribute vec2 corner;
uniform vec2 view;
uniform vec2 at;
uniform float ring;
varying vec2 place;
void main() {
  place = corner * ring * ${LENS_REACH.toFixed(1)};
  vec2 clip = (at + place) / view * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
}`;

const LENS_FRAGMENT = `
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 place;
uniform sampler2D sky;
uniform vec2 view;
uniform vec2 at;
uniform float ring;
void main() {
  float r = length(place) / ring;
  if (r > ${LENS_REACH.toFixed(1)}) discard;
  // The angle light is bent by falls with the distance it passes at. It is
  // let run out towards the rim, so that no edge shows.
  float bend = (1.0 - smoothstep(0.4, 1.0, r / ${LENS_REACH.toFixed(1)})) / max(r * r, 0.0001);
  vec2 from = (at + place * (1.0 - bend)) / view;
  vec2 inside = step(vec2(0.0), from) * step(from, vec2(1.0));
  // Close to the middle the whole sky is squeezed into next to nothing.
  gl_FragColor = texture2D(sky, vec2(from.x, 1.0 - from.y)) * inside.x * inside.y * smoothstep(0.2, 0.45, r);
}`;

// The gas a supernova throws out is a cloud of its own, drawn in a square
// that grows with it.
const GAS_VERTEX = `
attribute vec2 corner;
attribute vec2 at;
attribute vec4 cloud;
attribute vec4 made;
uniform vec2 view;
varying vec2 place;
varying vec4 gas;
varying vec4 of;
void main() {
  place = corner * 1.2;
  gas = cloud;
  of = made;
  // Each turns slowly, its own way and at its own pace.
  float turn = (fract(cloud.z * 7.3) < 0.5 ? -1.0 : 1.0) * (0.5 + 0.9 * fract(cloud.z * 3.7)) * cloud.y;
  mat2 turned = mat2(cos(turn), sin(turn), -sin(turn), cos(turn));
  vec2 clip = (at + turned * place * cloud.x) / view * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
}`;

const GAS_FRAGMENT = `
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 place;
varying vec4 gas;
varying vec4 of;
// Random numbers, which the graphics card blends into a smooth haze.
uniform sampler2D noise;
float haze(vec2 p) {
  vec2 f = fract(p);
  return texture2D(noise, (floor(p) + f * f * (3.0 - 2.0 * f) + 0.5) / 256.0).r;
}
float ridge(vec2 p) {
  return 1.0 - abs(2.0 * haze(p) - 1.0);
}
${TINT}void main() {
  float age = gas.y;
  float r = length(place);
  if (r > 1.2) discard;
  vec2 own = vec2(gas.z * 191.0 + 7.0, gas.z * 67.0 + 11.0);
  // It gets further on some sides than on others.
  vec2 way = place / max(r, 0.001);
  float reach = 0.46 + 0.6 * haze(way * 1.7 + own) + 0.24 * (haze(way * 5.0 + own.yx) - 0.5);
  // The outer layers of a light star drift off as a shell. Few of those are
  // round: one that turned fast is drawn out, and one with a companion
  // is laced up in the middle like an hourglass.
  float shed = step(1.5, of.z);
  float drawn = smoothstep(0.3, 0.6, of.w);
  float laced = smoothstep(0.62, 0.8, of.w);
  float along = abs(way.y);
  float shape = mix(1.0, 0.5 + 0.5 * along, drawn) * mix(1.0, 0.3 + 0.8 * smoothstep(0.1, 0.9, along), laced);
  reach = mix(reach, (0.78 + 0.3 * (reach - 0.76)) * shape, shed);
  float body = 1.0 - smoothstep(reach * mix(0.3, 0.72, shed), reach, r);
  if (body <= 0.0) discard;
  // Torn into threads, with finer ones showing the larger it gets.
  vec2 warp = vec2(haze(place * 1.7 + own.yx + age * 0.7), haze(place * 1.7 + own + 31.0 - age * 0.5));
  vec2 bent = place * 2.7 + own + 1.9 * warp;
  float thread = ridge(bent);
  float fine = ridge(bent * 2.3 + 17.0);
  float finest = ridge(bent * 5.3 + 5.0);
  float torn = pow(thread, 3.0) * 0.7 + pow(fine, 4.0) * (0.2 + 0.4 * thread) + pow(finest, 4.0) * thread * 0.45 * smoothstep(0.1, 0.45, age);
  float veil = 0.2 * haze(bent * 0.8 + 3.0) * haze(bent * 1.9 + 9.0);
  float dense = body * mix(0.7, torn + veil, smoothstep(0.0, 0.03, age));
  float rim = r / reach;
  // Some shells are a thin ring and some nearly full, and some stars let
  // go of a second one later, which follows inside the first.
  float hollow = fract(of.w * 13.7);
  float shell = 0.1 + 0.9 * smoothstep(0.5 * hollow, 0.45 + 0.42 * hollow, rim);
  float second = step(0.6, fract(of.w * 5.3)) * smoothstep(0.26, 0.4, rim) * (1.0 - smoothstep(0.42, 0.56, rim));
  dense = mix(dense, body * (shell + 0.8 * second) * (0.35 + 0.5 * thread + 0.5 * torn), shed);
  // How hot it is here. All of it cools, the dense threads first, for they
  // shine their heat away. The rim runs into what lies around and is
  // heated by that. A shell is lit by the bare core in its middle instead.
  float heat = 1.2 - 1.3 * age - 0.24 * thread + 0.24 * (rim - 0.5) + 0.55 * (warp.x - 0.5) + 0.12 * of.w;
  heat = mix(heat, 0.72 + 0.72 * fract(of.w * 8.9) - 0.55 * age - 0.6 * rim * rim + 0.25 * (warp.x - 0.5), shed);
  // Once it is thin, every element shines in lines of its own: helium
  // blue and calcium violet where it is hottest, oxygen teal, hydrogen
  // red, and sulphur a deep red that is the last to go out. What is left
  // is rust. Hydrogen this hot has violet lines too, but weaker ones.
  float knots = smoothstep(0.3, 0.7, haze(place * 1.6 + own + 53.0));
  float metals = clamp(1.0 - of.x - of.y, 0.0, 1.0);
  float white = step(0.5, of.z) * (1.0 - shed);
  float helium = 0.6 * of.y * smoothstep(0.86, 1.1, heat) * (1.0 - smoothstep(0.2, 0.7, rim));
  float oxygen = min(1.3, 0.45 + 2.6 * metals) * smoothstep(0.42, 0.7, heat) * (0.35 + 0.9 * knots) * (1.0 - 0.7 * white);
  float hydrogen = mix(0.35 + 1.3 * of.x, 1.2, white) * smoothstep(0.08, 0.34, heat) * (1.0 - 0.55 * smoothstep(0.6, 0.95, heat)) * (1.2 - 0.6 * knots);
  float sulphur = 0.75 * (1.0 - smoothstep(0.18, 0.5, heat));
  float veins = smoothstep(0.38, 0.68, haze(place * 2.1 + own.yx + 89.0));
  float calcium = min(1.5, 0.35 * of.x + 3.4 * metals) * smoothstep(0.6, 0.86, heat) * (0.12 + 1.1 * veins) * (1.0 - 0.6 * white);
  calcium *= calcium;
  vec4 lines = vec4(helium, oxygen, hydrogen, sulphur);
  lines *= lines;
  // A white dwarf has no hydrogen. Its iron and silicon glow like gold.
  vec3 red = mix(vec3(1.0, 0.17, 0.24), vec3(1.0, 0.62, 0.22), white);
  vec3 last = mix(vec3(0.34, 0.1, 0.05), mix(vec3(0.74, 0.07, 0.07), vec3(0.8, 0.27, 0.07), white), smoothstep(-0.05, 0.25, heat));
  vec3 thin = (vec3(0.56, 0.2, 1.0) * calcium + vec3(0.4, 0.52, 1.0) * lines.x + vec3(0.1, 0.84, 0.7) * lines.y + red * lines.z + last * lines.w) / max(0.001, calcium + lines.x + lines.y + lines.z + lines.w);
  // Before that it is so dense that it glows by its heat alone, as a star
  // does: from blue over white and gold to orange.
  vec3 fire = tint(mix(0.88, 0.24, smoothstep(0.0, 0.15, age + 0.03 * (rim - 0.5))));
  float clear = max(shed, smoothstep(0.08, 0.2, age + 0.06 * (rim - 0.5) + 0.12 * (warp.y - 0.5)));
  // Thin gas shines the less the cooler it is.
  vec3 colour = mix(fire, thin * mix(0.16, 1.0, smoothstep(0.0, 0.62, heat)), clear);
  // An ease-out: it dims fast at first and then ever more slowly. A shell
  // stays lit for longer, by the core it came from.
  colour *= dense * pow(1.0 - age, mix(1.8, 1.25, shed)) * gas.w;
  colour = max(vec3(0.0), colour + (texture2D(noise, gl_FragCoord.xy / 256.0).g - 0.5) / 255.0);
  // It hides some of what lies behind it. If all their light were added
  // up, many clouds on top of each other would turn white.
  gl_FragColor = vec4(colour, 0.65 * max(colour.r, max(colour.g, colour.b)));
}`;

// Lays what was painted aside over the whole sky.
const SHEET_VERTEX = `
attribute vec2 corner;
varying vec2 at;
void main() {
  at = corner * 0.5 + 0.5;
  gl_Position = vec4(corner, 0.0, 1.0);
}`;

const SHEET_FRAGMENT = `
precision mediump float;
uniform sampler2D sheet;
varying vec2 at;
void main() {
  gl_FragColor = texture2D(sheet, at);
}`;

// Shows the gas on its way from one painting of it to the next.
const VIEW_FRAGMENT = `
precision mediump float;
uniform sampler2D sheet;
uniform sampler2D later;
uniform float share;
varying vec2 at;
void main() {
  // Where it is thickest the stars in front of it still have to show.
  vec3 gas = mix(texture2D(sheet, at).rgb, texture2D(later, at).rgb, share);
  float light = max(gas.r, max(gas.g, gas.b));
  gas /= 1.0 + 0.3 * light * light;
  gl_FragColor = vec4(gas, max(gas.r, max(gas.g, gas.b)));
}`;

// The two triangles of a square.
const CORNERS = [-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1];
// The numbers each corner of a cloud takes, and how many there are in all.
const CLOUD = [["corner", 2], ["at", 2], ["cloud", 4], ["made", 4]];
const CLOUD_WIDTH = 12;
// The larger a cloud, the coarser the sheet it can be drawn on without
// losing any of its threads. Each sheet has half the size of the one before,
// and takes the clouds that are this many of its pixels in radius, or more.
const SHEETS = 4;
const SHEET_LEAST = 64;
// A frame that takes longer than this comes too late for a screen that
// shows sixty a second. One this short leaves time to spare.
const LATE_MS = 18.2;
const EARLY_MS = 17.2;

// Gas changes slowly, so it is painted over several frames, at least and at
// most this many, and the page shows how one painting turns into the next.
const ROUNDS = [4, 14];
// How many pixels of gas are painted in one frame, at least and at most. How
// many it is depends on how quick the graphics card turns out to be.
const STROKES = [3e5, 6e6];

/** Which sheet suits a cloud with this radius on the finest, and how much of
 * it is to be drawn on the next one already, so that it changes unseen. The
 * coarsest is only for when there is too much gas to paint it all in time:
 * `haste` says by how many sheets every cloud moves on. */
function sheetFor(radius, haste) {
  const level = Math.min(SHEETS - 1, Math.max(0, Math.min(SHEETS - 2, Math.log2(radius / SHEET_LEAST)) + haste));
  const on = Math.floor(level);
  const over = Math.max(0, (level - on - 0.75) * 4);
  return [on, over * over * (3 - 2 * over)];
}
// The same for a singularity, and how many can be drawn at once.
const PIT = [["corner", 2], ["at", 2], ["hole", 2]];
const PIT_WIDTH = 6;
const PITS = 1024;

// The gas of each cluster is a soft disc.
const GLOW_VERTEX = `
attribute vec2 at;
attribute vec4 glow;
uniform vec2 view;
uniform float beyond;
uniform float unit;
uniform float ratio;
uniform float widest;
varying vec3 colour;
void main() {
  colour = glow.rgb;
  vec2 clip = (at + beyond) / (view + 2.0 * beyond) * 2.0 - 1.0;
  gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = min(widest, unit * glow.a * ratio);
}`;

const GLOW_FRAGMENT = `
precision mediump float;
varying vec3 colour;
void main() {
  float d = length(gl_PointCoord - 0.5) * 2.0;
  vec3 c = colour * exp(-d * d * 4.5) * (1.0 - smoothstep(0.7, 1.0, d));
  gl_FragColor = vec4(c, max(c.r, max(c.g, c.b)));
}`;

/** Compiles a pair of shaders, or says why the sky cannot be drawn. */
function painter(gl, vertex, fragment) {
  const program = gl.createProgram();
  for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(shader));
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(program));
  return program;
}

function ordinal(n) {
  const tail = n % 100;
  const suffix = tail > 10 && tail < 14 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th";
  return `${n}${suffix}`;
}

const percent = (share) => `${Math.round(share * 100)}%`;

/** A number as people say it: two figures that count, and no more. */
const about = (number) => Number(number.toPrecision(2)).toLocaleString("en", { maximumSignificantDigits: 2 });

/** How hard a star blew up. The heavier it was, the brighter and larger its
 * end, and a supernova outshines everything around it. */
const violence = ({ mass, supernova }) => (supernova ? Math.min(3.6, Math.max(2.8, Math.sqrt(mass))) : Math.min(1.8, Math.sqrt(mass)));

/** Where its gas has drifted to in this many milliseconds. */
function drift(blast, since, across, down) {
  const gone = (COAST_MS / 1000) * (1 - Math.exp(-since / COAST_MS));
  return [blast.x + blast.vx * across * gone, blast.y + blast.vy * down * gone];
}

/**
 * How bright a star is drawn that gives off this much light, which is told
 * by factors from a hundred thousandth of the Sun to ten million suns. The
 * eye sees by factors too, or nothing but the brightest would show.
 */
const BRIGHT = Float32Array.from({ length: 1025 }, (_, nth) => Math.min(1.6, 0.05 + 1.05 * Math.max(0, nth / 512 - 1 / 6) ** 2.4));
const bright = (light) => BRIGHT[(light * 1024 + 0.5) | 0];

function explain(problem) {
  notice.hidden = false;
  notice.classList.add("trouble");
  notice.textContent = problem;
}

/** Everything the actors have reported about one sky, and what is drawn of it. */
/** The cores that are not needed for the page and for whatever else runs. */
const spareCores = () => Math.max(1, (navigator.hardwareConcurrency || 4) - 2);

/** How many stars to start with on this computer. Not every browser says how much memory there is. */
const fitting = () => Math.min(matchMedia("(pointer: coarse)").matches ? STARS_IN_HAND : MOST, spareCores() * STARS_A_CORE, (navigator.deviceMemory || 8) * STARS_A_GIGABYTE);

/** How many workers look after a sky of so many stars, in columns and rows. */
function grid(stars) {
  const wanted = Math.min(spareCores(), stars / STARS_A_WORKER);
  return GRIDS.find(([across, down]) => across * down >= wanted) ?? GRIDS.at(-1);
}

function blank() {
  const floats = () => new Float32Array(MOST);
  return {
    alive: new Uint8Array(MOST),
    // Whether it has been drawn where it is now.
    placed: new Uint8Array(MOST),
    // Whether it was in the window last time, and whether it has only just
    // formed.
    inView: new Uint8Array(MOST),
    // The stars whose way comes near the window, in no order, and whether a
    // star is one of them and is on this list. Of all the others the page
    // only knows that they are there.
    near: new Uint8Array(MOST),
    listed: new Uint8Array(MOST),
    list: new Uint32Array(MOST),
    listing: 0,
    fresh: new Uint8Array(MOST),
    // Which star has the number now, counted up with each new one, and
    // which one had the number of the star that this one became part of.
    birth: new Uint32Array(MOST),
    bond: new Uint32Array(MOST),
    formed: new Uint8Array(MOST),
    life: new Uint32Array(MOST),
    kind: new Uint8Array(MOST),
    // The cluster that supervises it, or -1 for the sky.
    cluster: new Int32Array(MOST).fill(-1),
    // The worker that told of it last.
    host: new Uint8Array(MOST),
    turn: new Uint32Array(MOST),
    seenAt: new Float64Array(MOST),
    // The way it said it would take, from where it is told to be: how the
    // pull on it bends that, where it ends, and how fast it is by then.
    way: { bendX: floats(), bendY: floats(), turnX: floats(), turnY: floats(), toX: floats(), toY: floats(), thenX: floats(), thenY: floats(), lasts: floats() },
    fadedAt: new Float64Array(MOST).fill(-1e9),
    flare: new Float32Array(MOST),
    flaredAt: new Float64Array(MOST).fill(-1e9),
    // How many stars are within its disc now, if it is a singularity, and
    // the same number as its glow follows it.
    inside: floats(),
    feast: floats(),
    // The star it has become part of.
    into: new Int32Array(MOST).fill(-1),
    told: { x: floats(), y: floats(), vx: floats(), vy: floats(), light: floats(), warmth: floats(), mass: floats(), swell: floats() },
    drawn: { light: floats(), warmth: floats(), mass: floats(), swell: floats() },
    // Where and when stars exploded, the newest over the oldest.
    blasts: Array.from({ length: NOVAE }, () => ({ x: 0, y: 0, vx: 0, vy: 0, at: -1e9, mass: 0, kind: 0, shed: false, supernova: false, vigour: 0, form: 0, hydrogen: 0, helium: 0 })),
    clusters: new Map(),
    // How many clouds of gas stars have left, and how many of them in a
    // supernova.
    blown: 0,
    novae: 0,
    supernovae: 0,
    reformed: 0,
    met: 0,
  };
}

async function open() {
  if (location.protocol === "file:") {
    explain("A browser will not load WebAssembly from a file. Run “make starburst” in the repository and open the address it prints.");
    return;
  }
  let module;
  try {
    module = await WebAssembly.compile(await (await fetch(new URL("./pkg/starburst_bg.wasm", import.meta.url))).arrayBuffer());
    await init({ module_or_path: module });
  } catch (error) {
    explain(`The actor runtime did not load: ${error.message}. Reload the page to try again.`);
    return;
  }

  const gl = canvas.getContext("webgl", { antialias: false });
  if (!gl) {
    explain("The sky is drawn with WebGL, which this browser has switched off. Turn on hardware acceleration and reload.");
    return;
  }
  let starProgram;
  let glowProgram;
  let gasProgram;
  let sheetProgram;
  let viewProgram;
  let holeProgram;
  let lensProgram;
  try {
    starProgram = painter(gl, STAR_VERTEX, STAR_FRAGMENT);
    glowProgram = painter(gl, GLOW_VERTEX, GLOW_FRAGMENT);
    gasProgram = painter(gl, GAS_VERTEX, GAS_FRAGMENT);
    sheetProgram = painter(gl, SHEET_VERTEX, SHEET_FRAGMENT);
    viewProgram = painter(gl, SHEET_VERTEX, VIEW_FRAGMENT);
    holeProgram = painter(gl, HOLE_VERTEX, HOLE_FRAGMENT);
    lensProgram = painter(gl, LENS_VERTEX, LENS_FRAGMENT);
  } catch (error) {
    explain(`This browser could not prepare the drawing of the sky: ${error.message}`);
    return;
  }

  // The canvas takes its final size once the type is in.
  await document.fonts.ready;
  const sky = $("sky");
  const [grain, widest, massive, limit, roomy] = Field.measures();
  const mostClusters = Math.ceil(MOST / 6) + 1;

  const largest = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE)[1];
  // Where every star is, and then what there is to draw this time: which
  // stars, where, and how they look.
  const places = new Float32Array(MOST * 2);
  const shining = new Uint32Array(MOST);
  const spots = new Float32Array(POINTS * 2);
  const looks = new Float32Array(POINTS * 4).fill(-1);
  const glowPlaces = new Float32Array(mostClusters * 2);
  const glows = new Float32Array(mostClusters * 4);
  const buffers = { places: gl.createBuffer(), looks: gl.createBuffer(), glowPlaces: gl.createBuffer(), glows: gl.createBuffer() };
  const bind = (program, name, width, buffer, data) => {
    const at = gl.getAttribLocation(program, name);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, data, gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(at);
    gl.vertexAttribPointer(at, width, gl.FLOAT, false, 0, 0);
  };
  // Gas is soft and covers a lot of sky, so it is drawn at half the size
  // or less, on sheets of its own.
  const sheets = Array.from({ length: SHEETS }, () => ({ paint: gl.createTexture(), easel: gl.createFramebuffer(), clouds: new Float32Array(NOVAE * 6 * CLOUD_WIDTH), count: 0, costs: new Float32Array(NOVAE), wide: 1, high: 1 }));
  // Finished paintings of the gas: the one before, the last one, and the
  // one that is being painted now, on the finest sheet.
  const album = [0, 1].map(() => ({ paint: gl.createTexture(), easel: gl.createFramebuffer() }));
  const pits = new Float32Array(PITS * 6 * PIT_WIDTH);
  const square = new Float32Array(CORNERS);
  const [cloudBuffer, pitBuffer, squareBuffer] = [gl.createBuffer(), gl.createBuffer(), gl.createBuffer()];
  // What lies behind a singularity, copied from the screen as large as that.
  const behind = { paint: gl.createTexture(), wide: 0, high: 0 };
  for (const { paint } of [...sheets, ...album, behind]) {
    gl.bindTexture(gl.TEXTURE_2D, paint);
    for (const [name, value] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) {
      gl.texParameteri(gl.TEXTURE_2D, name, value);
    }
  }
  const noise = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, noise);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 256, 256, 0, gl.RGBA, gl.UNSIGNED_BYTE, Uint8Array.from({ length: 256 * 256 * 4 }, () => Math.random() * 256));
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  /** Puts a square with these numbers at each corner into a list. */
  const lay = (list, index, stride, numbers) => {
    for (let corner = 0; corner < 6; corner += 1) {
      const to = (index * 6 + corner) * stride;
      list[to] = CORNERS[corner * 2];
      list[to + 1] = CORNERS[corner * 2 + 1];
      list.set(numbers, to + 2);
    }
  };
  /** Draws this many squares of a list. */
  const drawSquares = (program, buffer, list, parts, stride, count, first = 0) => {
    if (count === 0) return;
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
    gl.bufferData(gl.ARRAY_BUFFER, list.subarray(first * 6 * stride, (first + count) * 6 * stride), gl.DYNAMIC_DRAW);
    let from = 0;
    for (const [name, size] of parts) {
      const at = gl.getAttribLocation(program, name);
      gl.enableVertexAttribArray(at);
      gl.vertexAttribPointer(at, size, gl.FLOAT, false, stride * 4, from * 4);
      from += size;
    }
    gl.uniform2f(gl.getUniformLocation(program, "view"), width, height);
    gl.drawArrays(gl.TRIANGLES, 0, count * 6);
  };
  /** Lays a sheet over all that is being drawn on. */
  const laySheet = (paint) => {
    gl.useProgram(sheetProgram);
    gl.bindTexture(gl.TEXTURE_2D, paint);
    bind(sheetProgram, "corner", 2, squareBuffer, square);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
  };
  // The painting being made: which sheet and which cloud come next, how many
  // pixels it takes and how many of them are done, and in which of how many
  // frames it is.
  let painting;
  // How many pixels of gas there is time for in one frame.
  let strokes = 2e6;
  /** Goes on with the painting of the gas until this many pixels of it are
   * done. The largest clouds come first, each sheet lies on the next. */
  const paintGas = (until) => {
    while (painting.sheet < SHEETS && (painting.done < until || painting.round === painting.rounds)) {
      const { easel, clouds, count, costs, wide, high } = sheets[painting.sheet];
      gl.bindFramebuffer(gl.FRAMEBUFFER, easel);
      gl.viewport(0, 0, wide, high);
      if (painting.cloud === 0) {
        gl.clear(gl.COLOR_BUFFER_BIT);
        if (painting.sheet > 0) laySheet(sheets[painting.sheet - 1].paint);
      }
      const first = painting.cloud;
      while (painting.cloud < count && (painting.done < until || painting.round === painting.rounds)) {
        painting.done += costs[painting.cloud];
        painting.cloud += 1;
      }
      gl.bindTexture(gl.TEXTURE_2D, noise);
      gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      drawSquares(gasProgram, cloudBuffer, clouds, CLOUD, CLOUD_WIDTH, painting.cloud - first, first);
      gl.blendFunc(gl.ONE, gl.ONE);
      if (painting.cloud < count) break;
      painting.sheet += 1;
      painting.cloud = 0;
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, canvas.width, canvas.height);
  };
  /** Shows the gas, and paints on. `gather` lists the clouds as they will
   * look in so many milliseconds, and says how many pixels they are. */
  const drawGas = (gather, pace) => {
    if (!painting) {
      const rounds = Math.min(ROUNDS[1], Math.max(ROUNDS[0], Math.ceil(gather.last / strokes)));
      gather.last = gather(2 * rounds * pace);
      painting = { sheet: 0, cloud: 0, done: 0, whole: gather.last, round: 0, rounds };
    }
    painting.round += 1;
    const share = painting.round / painting.rounds;
    paintGas(painting.whole * share);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.useProgram(viewProgram);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, album[1].paint);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, album[0].paint);
    gl.uniform1i(gl.getUniformLocation(viewProgram, "later"), 1);
    gl.uniform1f(gl.getUniformLocation(viewProgram, "share"), share);
    bind(viewProgram, "corner", 2, squareBuffer, square);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
    if (painting.round < painting.rounds) return;
    // It is done. The oldest is painted over next.
    const finest = sheets[SHEETS - 1];
    const { paint, easel } = finest;
    [finest.paint, finest.easel] = [album[0].paint, album[0].easel];
    album[0] = album[1];
    album[1] = { paint, easel };
    painting = undefined;
  };
  /** Bends what has been drawn around each of these singularities. One after
   * another, so that where two are close each bends what the other did. */
  const drawLenses = (lenses) => {
    if (lenses.length === 0) return;
    gl.bindTexture(gl.TEXTURE_2D, behind.paint);
    if (behind.wide !== canvas.width || behind.high !== canvas.height) {
      [behind.wide, behind.high] = [canvas.width, canvas.height];
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, behind.wide, behind.high, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    }
    gl.useProgram(lensProgram);
    bind(lensProgram, "corner", 2, squareBuffer, square);
    const [at, ring] = ["at", "ring"].map((name) => gl.getUniformLocation(lensProgram, name));
    gl.uniform2f(gl.getUniformLocation(lensProgram, "view"), width, height);
    gl.disable(gl.BLEND);
    for (const [x, y, wide] of lenses) {
      // The screen counts its rows from below.
      const far = wide * LENS_REACH + 2;
      const [left, right] = [x - far, x + far].map((edge) => Math.min(behind.wide, Math.max(0, Math.round(edge * ratio))));
      const [low, top] = [height - y - far, height - y + far].map((edge) => Math.min(behind.high, Math.max(0, Math.round(edge * ratio))));
      if (right <= left || top <= low) continue;
      gl.copyTexSubImage2D(gl.TEXTURE_2D, 0, left, low, left, low, right - left, top - low);
      gl.uniform2f(at, x, y);
      gl.uniform1f(ring, wide);
      gl.drawArrays(gl.TRIANGLES, 0, 6);
    }
    gl.enable(gl.BLEND);
  };
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  gl.clearColor(0, 0, 0, 0);

  const pen = marks.getContext("2d");
  let ratio = 1;
  let width = 0;
  let height = 0;

  // The sky that is running, and what was asked of it.
  const crowd = $("stars");
  crowd.max = MOST;
  // The workers that look after it, each a patch.
  let hosts = [];
  // How many of them there are next to each other, either way, and where the
  // borders between their patches are.
  let plan = [1, 1];
  let borders;
  let s = blank();
  let stars = 0;
  // How large it is, in the unit the actors measure in.
  // The sky goes on beyond the screen, which shows the middle of it. All
  // places and lengths on the page count from the corner of what it shows.
  let wide = 1;
  let tall = 1;
  // How much of the width and of the height of the sky the screen shows.
  let shown = 1;
  /** How many stars this window has room for. */
  const windowful = () => Math.min(FULL, (canvas.clientWidth * canvas.clientHeight) / ROOM);
  /** Where in the window a place is that arrived as two shares of the sky. */
  const settle = (packed) => [packed & 0xffff, packed >>> 16].map((share, way) => (share / 65535 - (1 - shown) / 2) * ((way === 0 ? wide : tall) / shown));
  let shape = 1;
  let care = 0;
  let seed = crypto.getRandomValues(new Uint32Array(1))[0];

  /** Starts a sky. The same seed scatters the same stars. */
  function dawn(fresh) {
    for (const host of hosts) host.worker.terminate();
    if (fresh || stars === 0) {
      seed = fresh ? crypto.getRandomValues(new Uint32Array(1))[0] : seed;
      stars = Number(crowd.value);
      shape = Math.min(widest, Math.max(1 / widest, canvas.clientWidth / Math.max(1, canvas.clientHeight)));
    }
    s = blank();
    wipe();
    looks.fill(-1);
    hover(-1);
    shown = Math.sqrt(windowful() / Math.max(stars, roomy));
    [wide, tall] = Array.from(Field.extent(stars, shape), (side) => side * shown);
    plan = grid(stars);
    borders = Field.borders(...plan);
    hosts = staff(...plan);
    handledBefore = 0;
    rate = 0;
    notice.hidden = false;
    $("note").hidden = true;
  }

  /** Starts a worker for each patch of the sky. */
  function staff(across, down) {
    const all = Array.from({ length: across * down }, (_, nth) => {
      const worker = new Worker(new URL("./patch.js", import.meta.url), { type: "module" });
      const host = { worker, handled: 0, punctuality: [0, 0, 0], memory: 0, medium: 0, started: 0, ready: false, trouble: undefined, portrait: undefined };
      worker.addEventListener("message", ({ data }) => {
        // What a sky that was given up still had to say.
        if (hosts !== all) return;
        if (data.words) listen(data.words, nth, performance.now());
        Object.assign(host, { ...data, words: undefined, letters: undefined, trouble: host.trouble ?? data.trouble });
        if (data.portrait) describe(data.portrait);
        // Only now, so that whatever a star does in its next patch is told
        // of after what it did in this one.
        pass(all, data.letters ?? []);
      });
      worker.addEventListener("error", (event) => {
        host.trouble ??= event.message || "a worker did not start";
      });
      worker.postMessage({ module, open: [stars, shape, care, seed, nth, across, down] });
      return host;
    });
    return all;
  }

  /** Moves the borders towards where the most work is. A worker has twice as
   * much if it has twice as many stars, or if they report twice as often. */
  function balance() {
    if (hosts.length < 2 || !hosts.every((host) => host.ready)) return;
    const [held, busy] = [hosts.map(() => 0), hosts.map((host) => host.punctuality[0] - (host.beats ?? 0))];
    for (let star = 0; star < stars; star += 1) held[s.host[star]] += s.alive[star];
    for (const host of hosts) host.beats = host.punctuality[0];
    const [all, beats] = [held, busy].map((list) => Math.max(1, list.reduce((a, b) => a + b, 0)));
    borders = Field.eased(borders, Float64Array.from(held, (held, nth) => held / all + busy[nth] / beats), plan[0]);
    for (const { worker } of hosts) worker.postMessage({ borders });
  }

  /** Gives every letter to the worker whose number it begins with. */
  function pass(all, letters) {
    const bags = new Map();
    for (const letter of letters) {
      const bag = bags.get(letter[0]) ?? [];
      bag.push(letter.subarray(1));
      bags.set(letter[0], bag);
    }
    for (const [nth, bag] of bags) all[nth].worker.postMessage({ letters: bag }, bag.map((letter) => letter.buffer));
  }

  /** Pours heat into these stars: `percent` of what a star can take. */
  function heat(under, percent) {
    hosts.forEach(({ worker }, nth) => {
      const own = under.filter((star) => s.host[star] === nth);
      if (own.length > 0) worker.postMessage({ heat: { stars: Uint32Array.from(own), percent } });
    });
  }

  /** Asks a star to describe itself. */
  const inspect = (star) => hosts[s.host[star]].worker.postMessage({ inspect: star });
  const sum = (count) => hosts.reduce((total, host) => total + count(host), 0);

  function fit() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    ratio = Math.min(2, devicePixelRatio || 1);
    canvas.width = marks.width = Math.round(width * ratio);
    canvas.height = marks.height = Math.round(height * ratio);
    gl.viewport(0, 0, canvas.width, canvas.height);
    sheets.forEach((sheet, index) => {
      // The coarsest comes first.
      const part = 2 ** (SHEETS - index);
      [sheet.wide, sheet.high] = [Math.ceil(canvas.width / part), Math.ceil(canvas.height / part)];
    });
    wipe();
  }

  /** Starts over with clean sheets. */
  function wipe() {
    const { wide, high } = sheets[SHEETS - 1];
    for (const sheet of [...sheets, ...album.map((page) => ({ ...page, wide, high }))]) {
      gl.bindTexture(gl.TEXTURE_2D, sheet.paint);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, sheet.wide, sheet.high, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      gl.bindFramebuffer(gl.FRAMEBUFFER, sheet.easel);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, sheet.paint, 0);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    painting = undefined;
  }

  /** Two halves of a word, each a share of the most either way. */
  const moves = (word) => [((word & 0xffff) / 65535) * 2 - 1, ((word >>> 16) / 65535) * 2 - 1];

  /** Whether a star comes anywhere near the window until its next report. A
   * singularity is seen from further off, by the light it bends. */
  function passes(words, index, hole) {
    const [x, y] = settle(words[index + 1]);
    const [vx, vy] = moves(words[index + 2]);
    const [toX, toY] = settle(words[index + 4]);
    const [thenX, thenY] = moves(words[index + 5]);
    const lasts = (words[index + 6] & 0xffff) / 8192;
    // No way bends further from the straight line than this, and a star
    // whose next report is late goes on as it was.
    const bow = lasts * (Math.hypot(vx, vy) + Math.hypot(thenX, thenY)) * 0.5;
    const room = Math.max(wide, tall) * (hole ? 0.8 : 0.25) + bow;
    return Math.max(x, toX) > -room && Math.min(x, toX) < wide + room && Math.max(y, toY) > -room && Math.min(y, toY) < tall + room;
  }

  /** Takes in the way that a star is going to take until its next report. */
  function follow(who, words, index) {
    const [x, y] = settle(words[index + 1]);
    const [vx, vy] = moves(words[index + 2]);
    const [toX, toY] = settle(words[index + 4]);
    const [thenX, thenY] = moves(words[index + 5]);
    const lasts = Math.max(1, words[index + 6] & 0xffff) / 8192;
    const { told, way } = s;
    [told.x[who], told.y[who], told.vx[who], told.vy[who]] = [x, y, vx, vy];
    [way.toX[who], way.toY[who], way.thenX[who], way.thenY[who], way.lasts[who]] = [toX, toY, thenX, thenY, lasts];
    // The one cubic that begins and ends where and as fast as it says.
    const [wholeX, wholeY] = [(toX - x) / lasts, (toY - y) / lasts];
    way.bendX[who] = (3 * wholeX - 2 * vx - thenX) / lasts;
    way.bendY[who] = (3 * wholeY - 2 * vy - thenY) / lasts;
    way.turnX[who] = (vx + thenX - 2 * wholeX) / lasts ** 2;
    way.turnY[who] = (vy + thenY - 2 * wholeY) / lasts ** 2;
  }

  /** Takes in what the actors of a worker reported. */
  function listen(words, nth, now) {
    for (let index = 0; index + WORDS <= words.length; index += WORDS) {
      const [first, b, c, d] = [words[index], words[index + 1], words[index + 2], words[index + 3]];
      const kind = first >>> 28;
      const who = first & 0xffffff;
      if (kind === 2) {
        hosts[nth].started = who;
      } else if (kind === 10) {
        hosts[nth].ready = true;
      } else if (kind === 9) {
        hosts[nth].medium = b / 256;
      } else if (kind === 5) {
        const [x, y] = settle(b);
        s.clusters.set(who, { x, y, radius: grain, told: { x, y, radius: grain }, members: 0, stars: 0, cloud: 0, cloudDrawn: 0, metals: 0 });
      } else if (kind === 8) {
        const cluster = s.clusters.get(who);
        if (!cluster) continue;
        cluster.stars = (b & 0xffff) / 64;
        cluster.cloud = (b >>> 16) / 64;
        cluster.members = c & 0xffff;
        cluster.metals = ((c >>> 16) & 255) / 255;
      } else if (kind === 12) {
        const cluster = s.clusters.get(who);
        if (!cluster) continue;
        const [x, y] = settle(b);
        cluster.told = { x, y, radius: (c & 0xffff) / 65535 };
      } else if (kind === 13) {
        // Its stars move back out to the sky, or into another cluster.
        for (let star = 0; star < stars; star += 1) {
          if (s.cluster[star] === who) s.cluster[star] = -1;
        }
        s.clusters.delete(who);
      } else if (who >= MOST) {
        continue;
      } else if (kind === 0) {
        // It took in another star, and the energy of that lights it up.
        s.flare[who] = b / 255;
        s.flaredAt[who] = now;
      } else if (kind === 1) {
        s.host[who] = nth;
        s.kind[who] = (d >>> 24) & 7;
        s.near[who] = passes(words, index, s.kind[who] === HOLE) ? 1 : 0;
        if (!s.alive[who]) {
          // It starts dark where it is.
          s.alive[who] = 1;
          s.birth[who] += 1;
          s.into[who] = -1;
          s.placed[who] = 0;
          s.fresh[who] = 1;
          s.drawn.light[who] = 0;
          s.drawn.swell[who] = 0;
        }
        if (!s.near[who]) {
          // Gas can drift in from here if it explodes, but no more than that.
          const [x, y] = settle(b);
          [places[who * 2], places[who * 2 + 1]] = [(x * width) / wide, y * zoom()];
          [s.told.vx[who], s.told.vy[who]] = moves(c);
          continue;
        }
        if (!s.listed[who]) {
          s.listed[who] = 1;
          s.list[s.listing] = who;
          s.listing += 1;
        }
        follow(who, words, index);
        s.seenAt[who] = now;
        // How much light it gives off and how hot it is, both by factors.
        s.told.light[who] = (d & 255) / 255;
        s.told.warmth[who] = ((d >>> 8) & 255) / 255;
        s.told.mass[who] = (((d >>> 16) & 255) / 255) ** 2 * 100;
        s.told.swell[who] = (d >>> 27) / 31;
        if (s.kind[who] === HOLE) {
          // It gives off no light, and tells its mass more exactly.
          s.told.light[who] = 0;
          s.told.warmth[who] = 0;
          s.told.mass[who] = (d & 0xffff) / 16;
        }
      } else if (kind === 3 || kind === 15) {
        // It exploded, or it only let its outer layers drift off.
        const shed = kind === 15;
        if (!shed) s.alive[who] = 0;
        if (!shed) s[c === 1 ? "supernovae" : "novae"] += 1;
        // Its gas never gets further than this. If none of that comes into
        // the window there is nothing to draw.
        const room = height * (c === 1 && !shed ? 1.8 : 0.8);
        const [x, y] = [places[who * 2], places[who * 2 + 1]];
        if (x < -room || x > width + room || y < -room || y > height + room) continue;
        s.blasts[s.blown % NOVAE] = {
          x,
          y,
          vx: s.told.vx[who],
          vy: s.told.vy[who],
          at: now,
          hydrogen: (b & 255) / 255,
          helium: ((b >>> 8) & 255) / 255,
          mass: (((b >>> 16) & 255) / 255) ** 2 * 100,
          kind: shed ? GIANT : b >>> 24,
          shed,
          supernova: !shed && c === 1,
          // No two are alike: how hard the gas was blown away, and into
          // what shape.
          vigour: (s.blown * 0.7548776662) % 1,
          form: (s.blown * 0.569840291) % 1,
        };
        s.blown += 1;
      } else if (kind === 4) {
        s.alive[who] = 0;
        s.into[who] = -1;
        s.fadedAt[who] = now;
      } else if (kind === 14) {
        s.alive[who] = 0;
        s.into[who] = b;
        s.bond[who] = s.birth[b];
        s.fadedAt[who] = now;
        s.cluster[who] = -1;
        s.met += 1;
      } else if (kind === 6) {
        s.cluster[who] = b;
        s.turn[who] = c;
      } else if (kind === 11) {
        if (s.cluster[who] === b) s.cluster[who] = -1;
      } else if (kind === 7) {
        // A star that only changed clusters is the same star as before.
        s.reformed += s.formed[who] && s.life[who] !== b ? 1 : 0;
        s.formed[who] = 1;
        s.life[who] = b;
      }
    }
  }

  // The pointer.
  let hovered = -1;
  // How many stars are in the window.
  let inSight = 0;
  let pressed = false;
  let pointerX = 0;
  let pointerY = 0;
  let pouring = 0;

  /** The living stars within `radius` pixels of the pointer, nearest first. */
  function near(radius) {
    const found = [];
    for (const star of shining.subarray(0, inSight)) {
      if (!s.alive[star]) continue;
      const far = Math.hypot(places[star * 2] - pointerX, places[star * 2 + 1] - pointerY);
      if (far <= radius) found.push([far, star]);
    }
    return found.sort((a, b) => a[0] - b[0]).map(([, star]) => star);
  }

  function point(event) {
    const box = canvas.getBoundingClientRect();
    pointerX = event.clientX - box.left;
    pointerY = event.clientY - box.top;
    return near(18)[0] ?? -1;
  }

  /** The stars that would form again if this one exploded, itself included. */
  function kinOf(star) {
    const cluster = s.cluster[star];
    if (cluster < 0 || care === 0) return [star];
    // A cluster restarts with a star every star it took in after it.
    const kin = [];
    for (let other = 0; other < MOST; other += 1) {
      if (s.alive[other] && s.cluster[other] === cluster && (care === 1 || s.turn[other] >= s.turn[star])) kin.push(other);
    }
    return kin;
  }

  function hover(star) {
    if (star === hovered) return;
    hovered = star;
    if (star < 0) $("label").hidden = true;
    else inspect(star);
  }

  // How many pixels one unit is.
  const zoom = () => height / tall;
  const brush = () => Math.max(18, grain * zoom() * 3.5);
  const pour = () => {
    const under = near(brush());
    if (under.length > 0) heat(under, 16);
  };

  canvas.addEventListener("pointermove", (event) => hover(point(event)));
  canvas.addEventListener("pointerdown", (event) => {
    pressed = true;
    canvas.setPointerCapture(event.pointerId);
    const star = point(event);
    hover(star);
    if (star >= 0) heat([star], 45);
    clearInterval(pouring);
    pouring = setInterval(pour, 110);
  });
  let fading = 0;
  const release = (event) => {
    pressed = false;
    clearInterval(pouring);
    // A finger never leaves the way a mouse does, so its label times out.
    clearTimeout(fading);
    if (event.pointerType !== "mouse") fading = setTimeout(() => hover(-1), 2600);
  };
  canvas.addEventListener("pointerup", release);
  canvas.addEventListener("pointercancel", release);
  canvas.addEventListener("pointerleave", () => {
    if (!pressed) hover(-1);
  });

  /** Fills in the catalogue entry from a star's own reply. */
  function describe(portrait) {
    if (portrait.star !== hovered) return;
    const mass = Math.max(portrait.mass, 1e-9);
    const bound = portrait.cluster !== undefined;
    const what = ["", "A white dwarf. ", "A neutron star. ", "A singularity. ", "A red giant. "][portrait.kind];
    $("label-name").textContent = `star-${portrait.star}`;
    const keeper = bound ? `Cluster ${portrait.cluster} supervises it` : "The sky supervises it";
    const again = portrait.life > 0 ? ` It is the ${ordinal(portrait.life + 1)} star with this number.` : "";
    $("label-life").textContent = `${what}${keeper} and starts it again when it explodes.${again}`;
    const pulls = portrait.ghost > 0.005 ? ` It has radiated ${portrait.ghost.toFixed(2)} more away and still pulls with them.` : "";
    $("label-matter").textContent = `${portrait.mass.toFixed(2)} suns: ${percent(portrait.hydrogen / mass)} hydrogen, ${percent(portrait.helium / mass)} helium, ${percent(portrait.metals / mass)} heavier.${pulls}`;
    const dead = `${portrait.core.toFixed(2)} suns`;
    const heavy = `${dead} of it have burned out. A core of ${limit} collapses in a supernova.`;
    const end = portrait.core >= limit
      ? "too much to carry itself: it is about to go supernova."
      : `less than the ${limit} at which it would collapse: ${portrait.mass >= massive ? "it is about to end in a nova" : "it is about to shed its outer layers"} and leave a white dwarf.`;
    const swollen = `It has swollen up because its core has burned out. That weighs ${dead}, ${end}`;
    const fate = [heavy, `It has burned out and only cools. At ${limit} suns it would explode.`, "What is left of a star that exploded.", "Nothing that gets close gets away.", swollen][portrait.kind];
    const surface = portrait.luminosity > 0
      ? `It is ${about(portrait.radius)} times as wide as the Sun, gives off ${about(portrait.luminosity)} times the light and is ${about(portrait.temperature)} K at the surface.`
      : "No light gets out of it.";
    $("label-light").textContent = surface;
    $("label-heat").textContent = `At ${percent(portrait.heat)} of the heat it can take. ${fate}`;
    const others = kinOf(portrait.star).length - 1;
    const along = others === 0 ? "only this star starts again" : `${whole.format(others)} more start again with it`;
    const pace = `Moves ${((portrait.speed / tall) * 100).toFixed(1)}% of the screen's height a second and reckons with the ${portrait.neighbours} bodies closest to it one by one.`;
    $("label-care").textContent = bound ? `${pace} Its cluster restarts ${CARE[care].how}: if it explodes, ${along}.` : pace;
    $("label-ern").textContent = `This entry is its reply to a message. It answers as ${portrait.name}`;
    const label = $("label");
    label.hidden = false;
    const x = pointerX + 18 + label.offsetWidth > sky.clientWidth ? pointerX - 18 - label.offsetWidth : pointerX + 18;
    const y = Math.min(pointerY + 14, canvas.clientHeight - label.offsetHeight - 8);
    label.style.left = `${Math.max(8, x)}px`;
    label.style.top = `${Math.max(8, y)}px`;
  }

  /** Draws what is not a star: the brush, and the hovered star's course and kin. */
  let marked = false;
  function mark() {
    const busy = hovered >= 0 || pressed;
    if (!busy && !marked) return;
    pen.setTransform(ratio, 0, 0, ratio, 0, 0);
    pen.clearRect(0, 0, width, height);
    marked = busy;
    if (!busy) return;

    if (pressed) {
      pen.globalAlpha = 0.5;
      pen.lineWidth = 1;
      pen.strokeStyle = "#ffdf9e";
      pen.beginPath();
      pen.arc(pointerX, pointerY, brush(), 0, Math.PI * 2);
      pen.stroke();
    }
    if (hovered < 0 || !s.alive[hovered]) return;

    // A line along its velocity, as far as that takes it in two seconds,
    // and rings on the stars that would start again together with it.
    const kin = kinOf(hovered);
    const [x, y] = [places[hovered * 2], places[hovered * 2 + 1]];
    pen.globalAlpha = 0.8;
    pen.lineWidth = 1.5;
    pen.strokeStyle = "#a9c6ff";
    pen.beginPath();
    pen.moveTo(x, y);
    pen.lineTo(x + s.told.vx[hovered] * 2 * zoom(), y + s.told.vy[hovered] * 2 * zoom());
    pen.stroke();
    pen.lineWidth = 1;
    pen.strokeStyle = "#ece6d6";
    const ring = Math.max(3, grain * zoom() * 0.55);
    for (const star of kin) {
      pen.globalAlpha = star === hovered ? 0.95 : 0.5;
      pen.beginPath();
      pen.arc(places[star * 2], places[star * 2 + 1], star === hovered ? ring + 4 : ring, 0, Math.PI * 2);
      pen.stroke();
    }
  }

  // The discs of the singularities as they were just drawn.
  const discs = [];
  const tiles = Array.from({ length: TILES * TILES }, () => []);
  const tile = (at, whole) => Math.min(TILES - 1, Math.max(0, Math.floor((at / whole) * TILES)));
  // Where they bend light, and how wide the ring around each is.
  const lenses = [];
  let before = performance.now();
  let turn = 0;
  // How long a frame takes lately, and how much coarser gas is drawn for it.
  let pace = 1000 / 60;
  let haste = 0;
  /** Lists all the clouds there are to paint as they will look so many
   * milliseconds from now. Says how many pixels that is. */
  function gather(ahead) {
    const now = before + ahead;
    const [across, down] = [width / wide, zoom()];
    const unit = grain * down;
    let pixels = 1;
    for (const sheet of sheets) sheet.count = 0;
    // The more gas there is in the sky, the less each cloud of it shines.
    const glowing = s.blasts.filter((blast) => now - blast.at < GAS_MS).length;
    const shine = Math.min(1, Math.sqrt(140 / Math.max(1, glowing)));
    s.blasts.forEach((blast, index) => {
      if (now - blast.at >= GAS_MS) return;
      const since = Math.max(0, now - blast.at);
      const force = violence(blast);
      const [x, y] = drift(blast, since, across, down);
      const age = since / GAS_MS;
      if (age >= 0.94) return;
      // When there are more than can be drawn, the oldest quarter fades
      // before a new one takes its place.
      const newer = (((s.blown - 1 - index) % NOVAE) + NOVAE) % NOVAE;
      const room = Math.min(1, (4 * (NOVAE - 1 - newer)) / NOVAE);
      // It bursts out, and from then on grows ever faster: an ease-in.
      const burst = (2.5 + 3.5 * force) * (1 - Math.exp(-since / 350));
      const spread = (14 + 52 * force) * (0.6 + 0.9 * blast.vigour ** 2);
      // What a light star sheds drifts off evenly. Most of it stays small,
      // but a strong wind from the core blows some shells up enormously.
      const shell = 4 * force * (1 - Math.exp(-since / 1500)) + 13 * force * (1 + 8 * blast.vigour ** 4) * age ** 1.2;
      const radius = unit * (blast.shed ? shell : burst + spread * age ** 2);
      const rim = radius * 1.2;
      if (x < -rim || x > width + rim || y < -rim || y > height + rim) return;
      // The gas of a heavy star is hotter and takes longer to cool.
      const hot = blast.shed ? blast.form : Math.min(1, Math.max(0, (force - 0.9) / 1.3));
      const sort = blast.shed ? 2 : blast.kind === DWARF ? 1 : 0;
      const light = room * shine * (0.7 + 0.35 * force);
      const [on, over] = sheetFor((radius * ratio) / 2, haste);
      for (const [level, part] of [[on, 1 - over], [on + 1, over]]) {
        if (part === 0) continue;
        const sheet = sheets[SHEETS - 1 - level];
        lay(sheet.clouds, sheet.count, CLOUD_WIDTH, [x, y, radius, age, (index * 0.618) % 1, light * part, blast.hydrogen, blast.helium, sort, hot]);
        // Only what is in the window takes time.
        const side = (at, far) => Math.min(far, at + rim) - Math.max(0, at - rim);
        const cost = 300 + (side(x, width) * side(y, height) * ratio * ratio) / 4 ** (level + 1);
        sheet.costs[sheet.count] = cost;
        pixels += cost;
        sheet.count += 1;
      }
    });
    return pixels;
  }
  gather.last = 1;
  function frame(now) {
    // This comes first, so that an error in one frame does not stop the sky.
    requestAnimationFrame(frame);
    const passed = Math.min(0.1, (now - before) / 1000);
    before = now;
    pace += (passed * 1000 - pace) * 0.1;
    // Too slow: less gas a frame, and if even the most frames are not
    // enough for all of it then, a coarser look for it.
    const [least, most] = STROKES;
    if (pace > LATE_MS) strokes = Math.max(least, strokes * 0.97);
    else if (pace < EARLY_MS) strokes = Math.min(most, strokes * 1.004);
    if (gather.last > strokes * ROUNDS[1]) haste = Math.min(2, haste + 0.01);
    else if (gather.last < strokes * ROUNDS[1] * 0.5) haste = Math.max(0, haste - 0.004);

    const ease = 1 - Math.exp(-passed * 7);
    const glide = 1 - Math.exp(-passed * 8);
    const swell = 1 - Math.exp(-passed * 1.2);
    const [fed, drained] = [70, FEAST_MS].map((ms) => 1 - Math.exp((-passed * 1000) / ms));
    const [across, down] = [width / wide, zoom()];
    let deep = 0;
    discs.length = 0;
    lenses.length = 0;
    let points = 0;
    turn = (turn + 1) & 7;
    const { told, way, drawn } = s;
    let listed = 0;
    for (let nth = 0; nth < s.listing; nth += 1) {
      const star = s.list[nth];
      if (!s.near[star]) {
        // It has gone too far away to come back before it says so.
        s.listed[star] = 0;
        s.inView[star] = 0;
        s.placed[star] = 0;
        continue;
      }
      s.list[listed] = star;
      listed += 1;
      const lit = s.inView[star];
      // Nothing is fast enough to be missed if the page looks at what is
      // outside the window on every eighth frame only.
      if (!lit && (star & 7) !== turn) continue;
      const px = star * 2;
      const py = px + 1;
      const fade = s.alive[star] ? 1 : 1 - (now - s.fadedAt[star]) / FADE_MS;
      if (fade <= 0) {
        s.inView[star] = 0;
        s.listed[star] = 0;
        listed -= 1;
        continue;
      }
      if (s.alive[star]) {
        // It is on the way that it said it would take, or if that has
        // ended goes straight on from there. What is left of the last
        // error is made up for gently.
        // A report may come in after the moment this frame is drawn for. The
        // way close to a singularity bends so hard that a few milliseconds
        // back along it would be somewhere else entirely.
        const since = Math.max(0, now - s.seenAt[star]) / 1000;
        const over = since - way.lasts[star];
        let x;
        let y;
        let vx;
        let vy;
        if (over > 0) {
          vx = way.thenX[star] * across;
          vy = way.thenY[star] * down;
          x = way.toX[star] * across + vx * over;
          y = way.toY[star] * down + vy * over;
        } else {
          const bendX = way.bendX[star];
          const bendY = way.bendY[star];
          const turnX = way.turnX[star];
          const turnY = way.turnY[star];
          vx = (told.vx[star] + since * (2 * bendX + 3 * since * turnX)) * across;
          vy = (told.vy[star] + since * (2 * bendY + 3 * since * turnY)) * down;
          x = (told.x[star] + since * (told.vx[star] + since * (bendX + since * turnX))) * across;
          y = (told.y[star] + since * (told.vy[star] + since * (bendY + since * turnY))) * down;
        }
        if (s.placed[star] && lit) {
          places[px] += vx * passed;
          places[py] += vy * passed;
          places[px] += (x - places[px]) * glide;
          places[py] += (y - places[py]) * glide;
        } else {
          places[px] = x;
          places[py] = y;
          s.placed[star] = 1;
        }
      } else if (s.into[star] >= 0 && s.birth[s.into[star]] === s.bond[star]) {
        // It falls into the star it becomes part of, unless that is gone too
        // and another star far away has its number.
        places[px] += (places[s.into[star] * 2] - places[px]) * glide * 2;
        places[py] += (places[s.into[star] * 2 + 1] - places[py]) * glide * 2;
      }
      const kind = s.kind[star];
      // The ring of light around a singularity reaches further than it does.
      const edge = height * (kind === HOLE ? 0.6 : 0.15);
      if (places[px] < -edge || places[px] > width + edge || places[py] < -edge || places[py] > height + edge) {
        s.inView[star] = 0;
        continue;
      }
      // One that comes into view looks as it should from the first.
      const known = lit || !s.placed[star] || s.fresh[star];
      s.inView[star] = 1;
      s.fresh[star] = 0;
      const step = known ? ease : 1;
      drawn.light[star] += (told.light[star] - drawn.light[star]) * step;
      drawn.warmth[star] += (told.warmth[star] - drawn.warmth[star]) * step;
      drawn.swell[star] += (told.swell[star] - drawn.swell[star]) * step;
      // A singularity swells for a while when it takes in another.
      drawn.mass[star] += (told.mass[star] - drawn.mass[star]) * (known && kind === HOLE ? swell : step);
      const look = points * 4;
      looks[look] = -1;
      spots[points * 2] = places[px];
      spots[points * 2 + 1] = places[py];
      shining[points] = star;
      points += 1;
      if (kind === HOLE) {
        // It gives off no light. Only what is in its disc does.
        const more = s.inside[star] - s.feast[star];
        s.feast[star] += more * (more > 0 ? fed : drained);
        const light = (fade * 1.8 * s.feast[star]) / (s.feast[star] + FEAST);
        // Its dark core is as wide as its Schwarzschild radius says.
        const core = Field.horizon(s.drawn.mass[star]) * down;
        const side = Math.max(4.5 / ratio, core * 5);
        if (deep < PITS) lay(pits, deep, PIT_WIDTH, [places[px], places[py], light, side]);
        const ring = fade * Math.sqrt(core * (2.25 * core + LENS_DEPTH * down));
        // One that is too narrow to see would only cost time.
        if (ring * ratio > 1.5) lenses.push([places[px], places[py], ring]);
        discs.push([star, places[px], places[py], side * DISC]);
        s.inside[star] = 0;
        deep += 1;
      } else if (kind === NEUTRON) {
        // It turns, and its beam sweeps past.
        looks[look] = fade * (0.75 + 0.45 * Math.sin(now / 90 + star));
        looks[look + 1] = s.drawn.warmth[star];
        looks[look + 2] = 2.2;
      } else if (kind === DWARF) {
        looks[look] = fade * (0.2 + bright(s.drawn.light[star]));
        looks[look + 1] = s.drawn.warmth[star];
        looks[look + 2] = 1.7;
      } else {
        looks[look] = fade * bright(s.drawn.light[star]);
        looks[look + 1] = s.drawn.warmth[star];
        // A red giant swells ever faster until it ends.
        looks[look + 2] = (0.55 + 0.75 * Math.sqrt(drawn.mass[star])) * (1 + 1.5 * s.drawn.swell[star] ** 2);
      }
      if (now - s.flaredAt[star] < 6 * FLARE_MS && kind !== HOLE) looks[look] += fade * FLARE * s.flare[star] * Math.exp((s.flaredAt[star] - now) / FLARE_MS);
      looks[look + 3] = kind === GIANT || kind === 0 ? -1 + 0.9 * s.drawn.swell[star] : -1 - kind;
    }
    s.listing = listed;
    // Every star that is within a disc now feeds it, and so does one that
    // is falling into its middle. The window is laid out in tiles, each of
    // which knows the discs that reach into it.
    if (discs.length > 0) for (const list of tiles) list.length = 0;
    for (const disc of discs) {
      const [, left, top, reach] = disc;
      for (let row = tile(top - reach, height); row <= tile(top + reach, height); row += 1) {
        for (let column = tile(left - reach, width); column <= tile(left + reach, width); column += 1) tiles[column + row * TILES].push(disc);
      }
    }
    for (let nth = 0; discs.length > 0 && nth < points; nth += 1) {
      const star = shining[nth];
      if ((!s.alive[star] && s.into[star] < 0) || looks[nth * 4] < 0) continue;
      const x = spots[nth * 2];
      const y = spots[nth * 2 + 1];
      const here = tiles[tile(x, width) + tile(y, height) * TILES];
      for (let next = 0; next < here.length; next += 1) {
        const [hole, left, top, reach] = here[next];
        if ((x - left) ** 2 + (y - top) ** 2 < reach * reach) s.inside[hole] += 1;
      }
    }
    const unit = grain * down;
    inSight = points;
    for (const blast of s.blasts) {
      // A frame is dated by when it began, which can be just before the
      // page heard of the explosion.
      const since = Math.max(0, now - blast.at);
      const flash = since / (blast.supernova ? 2.4 * FLASH_MS : FLASH_MS);
      if (flash >= 1 || blast.shed) continue;
      const force = violence(blast);
      const [x, y] = drift(blast, since, across, down);
      looks.set([0.55 + 0.35 * force, 0, (13 + 12 * force) * (blast.supernova ? 2 : 1), flash], points * 4);
      spots[points * 2] = x;
      spots[points * 2 + 1] = y;
      points += 1;
    }

    // The gas of each cluster: blue while it is as the universe made it,
    // rose once supernovae have enriched it.
    let count = 0;
    for (const cluster of s.clusters.values()) {
      if (!cluster || count >= mostClusters) continue;
      const index = count;
      count += 1;
      for (const part of ["x", "y", "radius"]) cluster[part] += (cluster.told[part] - cluster[part]) * ease * 0.5;
      cluster.cloudDrawn += (cluster.cloud - cluster.cloudDrawn) * ease * 0.4;
      glowPlaces[index * 2] = cluster.x * across;
      glowPlaces[index * 2 + 1] = cluster.y * down;
      const amount = 0.05 + 0.07 * Math.min(1.5, cluster.cloudDrawn / (Math.max(1, cluster.members) * 0.1));
      const rich = Math.min(1, cluster.metals * 3.2);
      glows.set([amount * (0.25 + 0.95 * rich), amount * (0.5 - 0.3 * rich), amount * (1.25 - 0.6 * rich), 4 + (5 * cluster.radius) / grain], index * 4);
    }

    drawGas(gather, pace);
    // A point goes out as soon as its middle is off what is drawn on, with
    // all of its glow. So the stars are drawn on more than the screen shows.
    const spare = Math.ceil(largest / 2);
    gl.viewport(-spare, -spare, canvas.width + 2 * spare, canvas.height + 2 * spare);
    const light = [["at", 2, buffers.places, spots.subarray(0, points * 2)], ["look", 4, buffers.looks, looks.subarray(0, points * 4)]];
    for (const [program, total, pairs] of [
      [glowProgram, count, [["at", 2, buffers.glowPlaces, glowPlaces], ["glow", 4, buffers.glows, glows]]],
      [starProgram, points, light],
    ]) {
      if (total === 0) continue;
      gl.useProgram(program);
      for (const [name, size, buffer, data] of pairs) bind(program, name, size, buffer, data);
      gl.uniform2f(gl.getUniformLocation(program, "view"), width, height);
      gl.uniform1f(gl.getUniformLocation(program, "unit"), unit);
      gl.uniform1f(gl.getUniformLocation(program, "ratio"), ratio);
      gl.uniform1f(gl.getUniformLocation(program, "widest"), largest);
      gl.uniform1f(gl.getUniformLocation(program, "beyond"), spare / ratio);
      gl.drawArrays(gl.POINTS, 0, total);
    }
    gl.viewport(0, 0, canvas.width, canvas.height);
    drawLenses(lenses);
    // The singularities come last, over everything else.
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    drawSquares(holeProgram, pitBuffer, pits, PIT, PIT_WIDTH, Math.min(PITS, deep));
    gl.blendFunc(gl.ONE, gl.ONE);

    mark();
  }

  const show = () => {
    $("stars-out").textContent = whole.format(crowd.value);
    $("care-says").textContent = CARE[care].says;
  };
  // Another number of stars means a new sky, once the slider is let go.
  crowd.addEventListener("input", show);
  crowd.addEventListener("change", () => dawn(true));
  // Another way to restart stars means another sky: the same one, again.
  $("care").addEventListener("change", (event) => {
    care = Number(event.target.value);
    show();
    dawn(false);
  });
  $("again").addEventListener("click", () => dawn(true));

  // The running count, in words.
  let handledBefore = 0;
  let countedAt = performance.now();
  let rate = 0;
  function count() {
    const now = performance.now();
    const handled = sum((host) => host.handled);
    const fresh = Math.max(0, handled - handledBefore) / Math.max(0.001, (now - countedAt) / 1000);
    rate = rate === 0 ? fresh : rate * 0.6 + fresh * 0.4;
    handledBefore = handled;
    countedAt = now;

    const trouble = hosts.find((host) => host.trouble)?.trouble;
    if (trouble) {
      explain(`The sky stopped: ${trouble}. Reload the page to start a new one.`);
      return;
    }
    let free = 0;
    let bound = 0;
    let holes = 0;
    for (let star = 0; star < stars; star += 1) {
      if (!s.alive[star]) continue;
      if (s.cluster[star] < 0) free += 1;
      else bound += 1;
      holes += s.kind[star] === HOLE ? 1 : 0;
    }
    if (!hosts.every((host) => host.ready)) {
      notice.textContent = `Starting ${whole.format(stars)} stars. ${whole.format(sum((host) => host.started))} are waiting for first light.`;
    } else if (!notice.classList.contains("trouble")) {
      notice.hidden = true;
      $("note").hidden = false;
      $("free").textContent = whole.format(free);
      $("bound").textContent = whole.format(bound);
      $("clusters").textContent = whole.format(s.clusters.size);
      $("rate").textContent = whole.format(Math.round(rate / 10) * 10);
      $("novae").textContent = whole.format(s.novae);
      $("supernovae").textContent = whole.format(s.supernovae);
      $("formed").textContent = whole.format(s.reformed);
      $("met").textContent = whole.format(s.met);
      $("holes").textContent = whole.format(holes);
    }
    if (hovered >= 0) {
      if (s.alive[hovered]) inspect(hovered);
      else hover(-1);
    }
  }

  fit();
  // As many as this computer has cores for, until someone chooses.
  crowd.value = fitting();
  show();
  dawn(false);
  new ResizeObserver(fit).observe(canvas);
  // A browser may keep a page that someone has left, to go back to it at once.
  // It would keep all the stars too, so their workers end here. Whoever comes
  // back gets a new sky.
  addEventListener("pagehide", () => hosts.forEach(({ worker }) => worker.terminate()));
  addEventListener("pageshow", (event) => {
    if (event.persisted) location.reload();
  });
  // A hidden tab gets no frames, but the actors keep reporting.
  setInterval(count, 400);
  setInterval(balance, 1000);
  count();
  requestAnimationFrame(frame);
}

open();
