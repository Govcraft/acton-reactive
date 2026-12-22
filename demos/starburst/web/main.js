// Draws the sky and carries the pointer to the actors. Where a star
// drifts, how hot it is, when it explodes, which cluster takes it in and
// what forms in its place is decided in WebAssembly, by the actors
// themselves. This file only paints what they report.

import init, { Field } from "./pkg/starburst.js";

// How a cluster restarts its stars, in the order the actors number them.
const CARE = [
  { how: "one for one", says: "The cluster forms a new star in its place. The others burn on." },
  { how: "one for all", says: "The whole cluster collapses, and every star in it forms again." },
  { how: "rest for one", says: "Every star that joined the cluster after it forms again with it." },
];
const MOST = 3000;
const NOVA_MS = 950;
const FADE_MS = 260;

const $ = (id) => document.getElementById(id);
const canvas = $("lights");
const marks = $("marks");
const notice = $("notice");
const whole = new Intl.NumberFormat("en-US");

// Every star is one point. The shader gives a living star a core and a
// halo in the colour of its temperature, and an exploding one a flash
// and a ring that widens as it fades.
const STAR_VERTEX = `
attribute vec2 at;
attribute vec4 look;
uniform vec2 view;
uniform float unit;
uniform float ratio;
uniform float widest;
varying vec4 seen;
void main() {
  seen = look;
  float nova = look.w;
  float size = nova >= 0.0 ? unit * (5.0 + 16.0 * nova) : max(3.0, unit * look.z * (1.5 + 1.9 * max(look.x, 0.0)));
  vec2 clip = at / view * 2.0 - 1.0;
  bool hidden = look.x < 0.0 && nova < 0.0;
  gl_Position = hidden ? vec4(2.0, 2.0, 0.0, 1.0) : vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = min(widest, size * ratio);
}`;

const STAR_FRAGMENT = `
precision mediump float;
varying vec4 seen;
vec3 tint(float t) {
  vec3 ember = vec3(1.0, 0.27, 0.12);
  vec3 amber = vec3(1.0, 0.55, 0.22);
  vec3 sun = vec3(1.0, 0.84, 0.52);
  vec3 white = vec3(0.96, 0.96, 1.0);
  vec3 rigel = vec3(0.5, 0.68, 1.0);
  vec3 c = mix(ember, amber, smoothstep(0.05, 0.28, t));
  c = mix(c, sun, smoothstep(0.26, 0.46, t));
  c = mix(c, white, smoothstep(0.44, 0.62, t));
  return mix(c, rigel, smoothstep(0.6, 0.9, t));
}
void main() {
  float d = length(gl_PointCoord - 0.5) * 2.0;
  float edge = 1.0 - smoothstep(0.82, 1.0, d);
  vec3 colour;
  if (seen.w >= 0.0) {
    float age = seen.w;
    float width = 5.0 + 9.0 * (1.0 - age);
    float ring = exp(-pow((d - (0.12 + 0.76 * age)) * width, 2.0)) * (1.0 - age);
    float flash = exp(-d * d * (5.0 + 70.0 * age)) * pow(1.0 - age, 2.0) * 1.7;
    colour = mix(vec3(0.72, 0.85, 1.0), vec3(1.0, 0.5, 0.72), age) * ring * 0.85 + vec3(1.0, 0.97, 0.92) * flash;
  } else {
    float light = seen.x;
    float core = exp(-d * d * 30.0);
    float halo = exp(-d * d * 6.0);
    vec3 c = tint(seen.y);
    colour = c * (halo * 0.28 * light + core * (0.35 + 0.75 * light)) + vec3(1.0) * core * core * light * 0.3;
  }
  colour *= edge;
  gl_FragColor = vec4(colour, max(colour.r, max(colour.g, colour.b)));
}`;

// The gas of each cluster is a soft disc.
const GLOW_VERTEX = `
attribute vec2 at;
attribute vec4 glow;
uniform vec2 view;
uniform float unit;
uniform float ratio;
uniform float widest;
varying vec3 colour;
void main() {
  colour = glow.rgb;
  vec2 clip = at / view * 2.0 - 1.0;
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

function explain(problem) {
  notice.hidden = false;
  notice.classList.add("trouble");
  notice.textContent = problem;
}

/** Everything the actors have reported about one sky, and what is drawn of it. */
function blank() {
  const floats = () => new Float32Array(MOST);
  return {
    // 0 for a number no star has, 1 for a free star, 2 for one in a cluster.
    state: new Uint8Array(MOST),
    alive: new Uint8Array(MOST),
    placed: new Uint8Array(MOST),
    formed: new Uint8Array(MOST),
    life: new Uint32Array(MOST),
    cluster: new Int32Array(MOST).fill(-1),
    order: new Int32Array(MOST),
    turn: new Uint32Array(MOST),
    seenAt: new Float64Array(MOST),
    // Where a star of a cluster is drawn, measured from the middle of a
    // cluster that has not turned, and whether that is still to be worked
    // out from where it was drawn as a free star.
    local: new Float32Array(MOST * 2),
    fresh: new Uint8Array(MOST),
    told: { x: floats(), y: floats(), vx: floats(), vy: floats(), heat: floats(), warmth: floats(), mass: floats(), leanX: floats(), leanY: floats() },
    drawn: { heat: floats(), warmth: floats(), mass: floats(), leanX: floats(), leanY: floats() },
    burstAt: new Float64Array(MOST).fill(-1e9),
    fadedAt: new Float64Array(MOST).fill(-1e9),
    clusters: [],
    novae: 0,
    reformed: 0,
    merged: 0,
    medium: 0,
    ready: false,
  };
}

async function open() {
  if (location.protocol === "file:") {
    explain("A browser will not load WebAssembly from a file. Run “make starburst” in the repository and open the address it prints.");
    return;
  }
  try {
    await init();
  } catch (error) {
    explain(`The actor runtime did not load: ${error.message}. Run “make starburst” to build it, then reload.`);
    return;
  }

  const gl = canvas.getContext("webgl", { antialias: false });
  if (!gl) {
    explain("The sky is drawn with WebGL, which this browser has switched off. Turn on hardware acceleration and reload.");
    return;
  }
  let starProgram;
  let glowProgram;
  try {
    starProgram = painter(gl, STAR_VERTEX, STAR_FRAGMENT);
    glowProgram = painter(gl, GLOW_VERTEX, GLOW_FRAGMENT);
  } catch (error) {
    explain(`This browser could not prepare the drawing of the sky: ${error.message}`);
    return;
  }

  // The canvas takes its final size once the type is in.
  await document.fonts.ready;
  const sky = $("sky");
  const [grain, widest, massive] = Field.measures();
  const mostClusters = Math.ceil(MOST / 6) + 1;
  const slots = Field.slots(MOST);

  const largest = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE)[1];
  const places = new Float32Array(MOST * 2);
  const looks = new Float32Array(MOST * 4).fill(-1);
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
  gl.enable(gl.BLEND);
  gl.blendFunc(gl.ONE, gl.ONE);
  gl.clearColor(0, 0, 0, 0);

  const pen = marks.getContext("2d");
  let ratio = 1;
  let width = 0;
  let height = 0;

  // The sky that is running, and what was asked of it.
  const dials = ["shock", "cooling", "giants", "wind", "gravity"].map($);
  const dialled = () => Uint32Array.from(dials, (dial) => Number(dial.value));
  let field = null;
  let s = blank();
  let stars = 0;
  let wide = 1;
  let care = 0;
  let seed = crypto.getRandomValues(new Uint32Array(1))[0];

  /** Starts a sky. The same seed scatters the same stars. */
  function dawn(fresh) {
    if (field) field.free();
    if (fresh || stars === 0) {
      seed = fresh ? crypto.getRandomValues(new Uint32Array(1))[0] : seed;
      stars = Math.round(Math.min(MOST, Math.max(900, (canvas.clientWidth * canvas.clientHeight) / 380)));
      wide = Math.min(widest, Math.max(1 / widest, canvas.clientWidth / Math.max(1, canvas.clientHeight)));
    }
    s = blank();
    looks.fill(-1);
    hover(-1);
    field = new Field(stars, wide, care, seed, dialled());
    handledBefore = field.handled();
    rate = 0;
    notice.hidden = false;
    $("note").hidden = true;
  }

  function fit() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    ratio = Math.min(2, devicePixelRatio || 1);
    canvas.width = marks.width = Math.round(width * ratio);
    canvas.height = marks.height = Math.round(height * ratio);
    gl.viewport(0, 0, canvas.width, canvas.height);
  }

  /** Takes in everything the actors reported since the last call. */
  function listen(now) {
    const words = field.sightings();
    for (let index = 0; index + 3 < words.length; index += 4) {
      const [first, b, c, d] = [words[index], words[index + 1], words[index + 2], words[index + 3]];
      const kind = first >>> 28;
      const who = first & 0xffffff;
      if (kind === 10) {
        s.ready = true;
      } else if (kind === 9) {
        s.medium = b / 256;
      } else if (kind === 5) {
        const [x, y] = [((b & 0xffff) / 65535) * wide, (b >>> 16) / 65535];
        s.clusters[who] = {
          x,
          y,
          // What it last said: where it was, how it drifted and turned.
          told: { x, y, vx: 0, vy: 0, angle: 0, spin: 0, at: now },
          angle: 0,
          cos: 1,
          sin: 0,
          members: [],
          stars: 0,
          cloud: 0,
          cloudDrawn: 0,
          metals: 0,
          grown: 0,
        };
      } else if (kind === 8) {
        const cluster = s.clusters[who];
        if (!cluster) continue;
        cluster.stars = (b & 0xffff) / 256;
        cluster.cloud = (b >>> 16) / 256;
        cluster.metals = ((c >>> 16) & 255) / 255;
      } else if (kind === 12) {
        const cluster = s.clusters[who];
        if (!cluster) continue;
        cluster.told = {
          x: ((b & 0xffff) / 65535) * wide,
          y: (b >>> 16) / 65535,
          vx: (((c & 0xffff) / 65535) * 2 - 1) * 0.25,
          vy: (((c >>> 16) / 65535) * 2 - 1) * 0.25,
          angle: ((d & 0xffff) / 65535) * Math.PI * 2,
          spin: ((d >>> 16) / 65535) * 4 - 2,
          at: now,
        };
      } else if (kind === 13) {
        // It ran into a heavier cluster and let its stars go. Any that
        // are still here drift on from where they are drawn.
        const cluster = s.clusters[who];
        if (!cluster) continue;
        for (const star of cluster.members) {
          if (star === undefined || s.cluster[star] !== who) continue;
          setFree(s, star, now);
        }
        delete s.clusters[who];
        s.merged += 1;
      } else if (who >= MOST) {
        continue;
      } else if (kind === 1) {
        s.told.x[who] = ((b & 0xffff) / 65535) * wide;
        s.told.y[who] = (b >>> 16) / 65535;
        s.told.vx[who] = (((c & 0xffff) / 65535) * 2 - 1) * 0.25;
        s.told.vy[who] = (((c >>> 16) / 65535) * 2 - 1) * 0.25;
        s.seenAt[who] = now;
        s.told.heat[who] = (d & 255) / 255;
        s.told.warmth[who] = ((d >>> 8) & 255) / 255;
        s.told.mass[who] = (((d >>> 16) & 255) / 255) * 2;
        if (!s.alive[who]) {
          // A star nobody had seen: it starts dark where it is.
          s.alive[who] = 1;
          s.state[who] = 1;
          s.placed[who] = 0;
          s.cluster[who] = -1;
          s.drawn.heat[who] = 0;
        }
      } else if (kind === 2) {
        s.told.leanX[who] = ((c & 0xffff) / 65535) * 2 - 1;
        s.told.leanY[who] = ((c >>> 16) / 65535) * 2 - 1;
        s.told.heat[who] = (d & 255) / 255;
        s.told.warmth[who] = ((d >>> 8) & 255) / 255;
        s.told.mass[who] = (((d >>> 16) & 255) / 255) * 2;
      } else if (kind === 3) {
        s.burstAt[who] = now;
        s.novae += 1;
      } else if (kind === 4) {
        s.alive[who] = 0;
        s.fadedAt[who] = now;
        if (s.state[who] === 1) s.state[who] = 0;
      } else if (kind === 6) {
        const cluster = s.clusters[b];
        if (!cluster) continue;
        s.state[who] = 2;
        s.cluster[who] = b;
        s.order[who] = c;
        s.turn[who] = d;
        s.told.leanX[who] = s.told.leanY[who] = s.drawn.leanX[who] = s.drawn.leanY[who] = 0;
        s.fresh[who] = 1;
        cluster.members[c] = who;
      } else if (kind === 11) {
        // Thrown out of its cluster: it is a free star again.
        const cluster = s.clusters[b];
        if (cluster && cluster.members[s.order[who]] === who) delete cluster.members[s.order[who]];
        setFree(s, who, now);
      } else if (kind === 7) {
        if (!s.alive[who]) s.drawn.heat[who] = 0;
        s.alive[who] = 1;
        // A star that only changed clusters is the same star as before.
        s.reformed += s.formed[who] && s.life[who] !== b ? 1 : 0;
        s.formed[who] = 1;
        s.life[who] = b;
      }
    }
  }

  /** A star of a cluster is free again: it drifts on from where it is drawn. */
  function setFree(s, star, now) {
    s.state[star] = 1;
    s.cluster[star] = -1;
    s.seenAt[star] = now;
    s.told.x[star] = places[star * 2] / (width / wide);
    s.told.y[star] = places[star * 2 + 1] / height;
    s.told.vx[star] = s.told.vy[star] = 0;
  }

  // The pointer.
  let hovered = -1;
  let kin = [];
  let reached = [];
  let pressed = false;
  let pointerX = 0;
  let pointerY = 0;
  let pouring = 0;

  /** The living stars within `radius` pixels of the pointer, nearest first. */
  function near(radius) {
    const found = [];
    for (let star = 0; star < MOST; star += 1) {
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
    const cluster = s.clusters[s.cluster[star]];
    if (!cluster || care === 0) return [star];
    // A cluster restarts with a star every star it took in after it.
    return cluster.members.filter((member) => member !== undefined && (care === 1 || s.turn[member] >= s.turn[star]));
  }

  /** The stars this one exchanges light with. A free star has none. */
  function reachedBy(star) {
    const cluster = s.clusters[s.cluster[star]];
    if (!cluster) return [];
    const orders = Field.linked(s.order[star], cluster.members.length);
    return Array.from(orders, (order) => cluster.members[order]).filter((member) => member !== undefined);
  }

  function hover(star) {
    if (star === hovered) return;
    hovered = star;
    if (star < 0) $("label").hidden = true;
    else field.inspect(star);
  }

  const brush = () => Math.max(18, grain * height * 3.5);
  const pour = () => {
    const under = near(brush());
    if (under.length > 0) field.heat(Uint32Array.from(under), 16);
  };

  canvas.addEventListener("pointermove", (event) => hover(point(event)));
  canvas.addEventListener("pointerdown", (event) => {
    pressed = true;
    canvas.setPointerCapture(event.pointerId);
    const star = point(event);
    hover(star);
    if (star >= 0) field.heat(Uint32Array.of(star), 45);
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
    $("label-name").textContent = `star-${portrait.star}`;
    if (bound) {
      const again = portrait.life > 0 ? ` It is the ${ordinal(portrait.life + 1)} star with this number.` : "";
      $("label-life").textContent = `Cluster ${portrait.cluster} supervises it and forms a new star here when this one explodes.${again}`;
    } else {
      const origin = portrait.life > 0 ? "It gathered from the gas earlier supernovae left." : "It has drifted since the sky began.";
      $("label-life").textContent = `A free star. ${origin} Nobody supervises it, so its supernova is its end.`;
    }
    $("label-matter").textContent = `${portrait.mass.toFixed(2)} suns: ${percent(portrait.hydrogen / mass)} hydrogen, ${percent(portrait.helium / mass)} helium, ${percent(portrait.metals / mass)} heavier.`;
    const fate = portrait.hydrogen <= 0 ? "It has burned all its hydrogen and gone dark." : portrait.mass >= massive ? "Heavy enough to collapse into a supernova when its hydrogen is gone." : "Too light to end in a supernova on its own.";
    $("label-heat").textContent = `At ${percent(portrait.heat)} of the heat it can take. ${fate}`;
    const others = kinOf(portrait.star).length - 1;
    const along = others === 0 ? "only this star forms again" : `${whole.format(others)} more form again with it`;
    $("label-care").textContent = bound
      ? `Shines on ${portrait.neighbours} neighbours. Its cluster restarts ${CARE[care].how}: if it explodes, ${along}.`
      : "Space tells it what pulls on it. It shines on nobody yet.";
    $("label-ern").textContent = `This entry is its reply to a message. It answers as ${portrait.name}`;
    const label = $("label");
    label.hidden = false;
    const x = pointerX + 18 + label.offsetWidth > sky.clientWidth ? pointerX - 18 - label.offsetWidth : pointerX + 18;
    const y = Math.min(pointerY + 14, canvas.clientHeight - label.offsetHeight - 8);
    label.style.left = `${Math.max(8, x)}px`;
    label.style.top = `${Math.max(8, y)}px`;
  }

  /** Draws what is not a star: the brush and the hovered star's ties. */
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

    // Lines to the stars it messages, rings on the stars that would form
    // again together with it.
    kin = kinOf(hovered);
    reached = reachedBy(hovered);
    const [x, y] = [places[hovered * 2], places[hovered * 2 + 1]];
    pen.globalAlpha = 0.5;
    pen.lineWidth = 1;
    pen.strokeStyle = "#a9c6ff";
    pen.beginPath();
    for (const other of reached) {
      pen.moveTo(x, y);
      pen.lineTo(places[other * 2], places[other * 2 + 1]);
    }
    pen.stroke();
    pen.strokeStyle = "#ece6d6";
    const ring = Math.max(3, grain * height * 0.55);
    for (const star of kin) {
      pen.globalAlpha = star === hovered ? 0.95 : 0.5;
      pen.beginPath();
      pen.arc(places[star * 2], places[star * 2 + 1], star === hovered ? ring + 4 : ring, 0, Math.PI * 2);
      pen.stroke();
    }
  }

  let before = performance.now();
  function frame(now) {
    const passed = Math.min(0.1, (now - before) / 1000);
    before = now;
    listen(now);
    const portrait = field.portrait();
    if (portrait) describe(portrait);

    const ease = 1 - Math.exp(-passed * 7);
    const glide = 1 - Math.exp(-passed * 9);
    const settle = 1 - Math.exp(-passed * 2.6);
    const across = width / wide;
    // Each cluster drifts and turns on from what it last said.
    for (const cluster of s.clusters) {
      if (!cluster) continue;
      const told = cluster.told;
      const since = Math.min(1, (now - told.at) / 1000);
      cluster.x += (told.x + told.vx * since - cluster.x) * glide;
      cluster.y += (told.y + told.vy * since - cluster.y) * glide;
      // The short way round to the angle it should have.
      const ahead = told.angle + told.spin * since - cluster.angle;
      cluster.angle += Math.atan2(Math.sin(ahead), Math.cos(ahead)) * glide;
      cluster.cos = Math.cos(cluster.angle);
      cluster.sin = Math.sin(cluster.angle);
    }
    for (let star = 0; star < MOST; star += 1) {
      const look = star * 4;
      const blast = (now - s.burstAt[star]) / NOVA_MS;
      if (s.state[star] === 0 && blast >= 1 && now - s.fadedAt[star] > FADE_MS) {
        looks[look] = looks[look + 3] = -1;
        continue;
      }
      // Where it should be: in its place in a cluster, or where it said
      // it was plus how far it has drifted since.
      const cluster = s.clusters[s.cluster[star]];
      let x;
      let y;
      if (cluster) {
        const order = s.order[star];
        const [cx, cy] = [cluster.x * across, cluster.y * height];
        // Its place turns with the cluster. Heavy neighbours draw it a
        // little out of it.
        const tx = slots[order * 2] + s.drawn.leanX[star] * grain * 0.8;
        const ty = slots[order * 2 + 1] + s.drawn.leanY[star] * grain * 0.8;
        if (s.fresh[star] && s.placed[star]) {
          // It slides into its place from where it joined.
          const [dx, dy] = [(places[star * 2] - cx) / height, (places[star * 2 + 1] - cy) / height];
          s.local[star * 2] = dx * cluster.cos + dy * cluster.sin;
          s.local[star * 2 + 1] = dy * cluster.cos - dx * cluster.sin;
        } else if (s.fresh[star]) {
          s.local[star * 2] = tx;
          s.local[star * 2 + 1] = ty;
        }
        s.fresh[star] = 0;
        s.local[star * 2] += (tx - s.local[star * 2]) * settle;
        s.local[star * 2 + 1] += (ty - s.local[star * 2 + 1]) * settle;
        const [lx, ly] = [s.local[star * 2], s.local[star * 2 + 1]];
        places[star * 2] = cx + (lx * cluster.cos - ly * cluster.sin) * height;
        places[star * 2 + 1] = cy + (lx * cluster.sin + ly * cluster.cos) * height;
        s.placed[star] = 1;
        x = places[star * 2];
        y = places[star * 2 + 1];
      } else {
        const since = Math.min(1.5, (now - s.seenAt[star]) / 1000);
        x = (s.told.x[star] + s.told.vx[star] * since) * across;
        y = (s.told.y[star] + s.told.vy[star] * since) * height;
      }
      if (s.placed[star]) {
        places[star * 2] += (x - places[star * 2]) * glide;
        places[star * 2 + 1] += (y - places[star * 2 + 1]) * glide;
      } else {
        places[star * 2] = x;
        places[star * 2 + 1] = y;
        s.placed[star] = 1;
      }

      for (const part of ["heat", "warmth", "mass", "leanX", "leanY"]) {
        s.drawn[part][star] += (s.told[part][star] - s.drawn[part][star]) * ease;
      }
      if (blast < 1) {
        looks[look] = -1;
        looks[look + 3] = blast;
      } else if (s.alive[star]) {
        const heat = s.drawn.heat[star];
        looks[look] = 0.1 + 1.1 * heat ** 1.6;
        looks[look + 1] = s.drawn.warmth[star];
        looks[look + 2] = 0.6 + 0.7 * Math.min(1.6, s.drawn.mass[star]);
        looks[look + 3] = -1;
      } else {
        // A star that stopped without exploding dims out.
        const fade = 1 - (now - s.fadedAt[star]) / FADE_MS;
        looks[look] = fade > 0 ? Math.max(0, looks[look]) * fade : -1;
        looks[look + 3] = -1;
      }
    }

    // The gas of each cluster: blue while it is as the universe made it,
    // rose once supernovae have enriched it.
    let count = 0;
    for (const cluster of s.clusters) {
      if (!cluster || count >= mostClusters) continue;
      const index = count;
      count += 1;
      const members = Math.max(1, cluster.members.length);
      cluster.cloudDrawn += (cluster.cloud - cluster.cloudDrawn) * ease * 0.4;
      cluster.grown += (members - cluster.grown) * ease * 0.3;
      glowPlaces[index * 2] = cluster.x * across;
      glowPlaces[index * 2 + 1] = cluster.y * height;
      const amount = 0.05 + 0.07 * Math.min(1.5, cluster.cloudDrawn / (members * 0.25));
      const rich = Math.min(1, cluster.metals * 3.2);
      glows.set([amount * (0.25 + 0.95 * rich), amount * (0.5 - 0.3 * rich), amount * (1.25 - 0.6 * rich), 3.4 * (Math.sqrt(cluster.grown) + 2)], index * 4);
    }

    gl.clear(gl.COLOR_BUFFER_BIT);
    const unit = grain * height;
    for (const [program, total, pairs] of [
      [glowProgram, count, [["at", 2, buffers.glowPlaces, glowPlaces], ["glow", 4, buffers.glows, glows]]],
      [starProgram, MOST, [["at", 2, buffers.places, places], ["look", 4, buffers.looks, looks]]],
    ]) {
      if (total === 0) continue;
      gl.useProgram(program);
      for (const [name, size, buffer, data] of pairs) bind(program, name, size, buffer, data);
      gl.uniform2f(gl.getUniformLocation(program, "view"), width, height);
      gl.uniform1f(gl.getUniformLocation(program, "unit"), unit);
      gl.uniform1f(gl.getUniformLocation(program, "ratio"), ratio);
      gl.uniform1f(gl.getUniformLocation(program, "widest"), largest);
      gl.drawArrays(gl.POINTS, 0, total);
    }

    mark();
    requestAnimationFrame(frame);
  }

  // The dials change the laws of the sky that is running.
  const spoken = {
    shock: (v) => `${v}% of the limit`,
    cooling: (v) => `${(v / 1000).toFixed(1)} s`,
    giants: (v) => `${v}% of newborns`,
    wind: (v) => `${(v / 10).toFixed(1)}% a beat`,
    gravity: (v) => `${v}% of usual`,
  };
  const show = () => {
    for (const dial of dials) $(`${dial.id}-out`).textContent = spoken[dial.id](Number(dial.value));
    $("care-says").textContent = CARE[care].says;
  };
  $("dials").addEventListener("input", () => {
    show();
    field.decree(dialled());
  });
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
    listen(now);
    const handled = field.handled();
    const fresh = ((handled - handledBefore) >>> 0) / Math.max(0.001, (now - countedAt) / 1000);
    rate = rate === 0 ? fresh : rate * 0.6 + fresh * 0.4;
    handledBefore = handled;
    countedAt = now;

    const trouble = field.trouble();
    if (trouble) {
      explain(`The sky stopped: ${trouble}. Reload the page to start a new one.`);
      return;
    }
    let free = 0;
    let bound = 0;
    for (let star = 0; star < MOST; star += 1) {
      free += s.state[star] === 1 ? 1 : 0;
      bound += s.state[star] === 2 ? 1 : 0;
    }
    if (!s.ready) {
      notice.textContent = `Starting ${whole.format(stars)} stars. ${whole.format(free)} are burning.`;
    } else if (!notice.classList.contains("trouble")) {
      notice.hidden = true;
      $("note").hidden = false;
      $("free").textContent = whole.format(free);
      $("bound").textContent = whole.format(bound);
      $("clusters").textContent = whole.format(s.clusters.filter(Boolean).length);
      $("rate").textContent = whole.format(Math.round(rate / 10) * 10);
      $("novae").textContent = whole.format(s.novae);
      $("formed").textContent = whole.format(s.reformed);
    }
    if (hovered >= 0) {
      if (s.alive[hovered]) field.inspect(hovered);
      else hover(-1);
    }
  }

  show();
  fit();
  dawn(false);
  new ResizeObserver(fit).observe(canvas);
  // A hidden tab gets no frames, but the actors keep reporting.
  setInterval(count, 400);
  count();
  requestAnimationFrame(frame);
}

open();
