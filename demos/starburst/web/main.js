// Draws the sky and carries the pointer to the actors. Every decision
// about how hot a star is, when it explodes and what forms in its place
// is made in WebAssembly, by the actors themselves. This file only
// paints what they report.

import init, { Field } from "./pkg/starburst.js";

const STRATEGY = ["one for one", "one for all", "rest for one"];
// How each galaxy is seen: how far it is tipped away from us, which way
// its long axis points and how fast it turns, in radians a second.
const VIEW = [
  { tilt: 0.6, slant: -0.42, spin: 0.03 },
  { tilt: 0.8, slant: 0.5, spin: -0.022 },
  { tilt: 0.9, slant: 0.1, spin: 0.012 },
];
const NOVA_MS = 950;
const FADE_MS = 260;
const FLARE_MS = 1800;
const BACKDROP = 420;

const $ = (id) => document.getElementById(id);
const canvas = $("lights");
const marks = $("marks");
const notice = $("notice");
const whole = new Intl.NumberFormat("en-US");
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;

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
  float size = nova >= 0.0 ? unit * (3.0 + 11.0 * nova) : max(4.0, unit * look.z * (1.6 + 2.4 * max(look.x, 0.0)));
  vec2 clip = at / view * 2.0 - 1.0;
  bool hidden = look.x < 0.0 && nova < 0.0;
  gl_Position = hidden ? vec4(2.0, 2.0, 0.0, 1.0) : vec4(clip.x, -clip.y, 0.0, 1.0);
  gl_PointSize = min(widest, size * ratio);
}`;

const STAR_FRAGMENT = `
precision mediump float;
varying vec4 seen;
vec3 tint(float t) {
  vec3 ember = vec3(1.0, 0.33, 0.16);
  vec3 amber = vec3(1.0, 0.62, 0.3);
  vec3 sun = vec3(1.0, 0.86, 0.6);
  vec3 white = vec3(1.0, 0.97, 0.92);
  vec3 rigel = vec3(0.62, 0.76, 1.0);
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
    float core = exp(-d * d * 42.0);
    float halo = exp(-d * d * 7.0);
    vec3 c = tint(seen.y);
    colour = c * (halo * 0.5 * light + core * (0.3 + 0.9 * light)) + vec3(1.0) * core * core * light * 0.55;
  }
  colour *= edge;
  gl_FragColor = vec4(colour, max(colour.r, max(colour.g, colour.b)));
}`;

// The gas of each cluster and the glow of each core are soft discs.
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

  // The canvas takes its final size once the type is in.
  await document.fonts.ready;
  const sky = $("sky");
  const wanted = Math.round(Math.min(3000, Math.max(900, (canvas.clientWidth * canvas.clientHeight) / 380)));
  const seed = crypto.getRandomValues(new Uint32Array(1))[0];
  const field = new Field(wanted, seed);
  const [stars, clusters, crowd] = field.layout();
  const each = stars / 3;
  const grain = field.grain();
  const home = field.homes();
  const centre = field.centres();
  const galaxyOf = (star) => Math.min(2, Math.floor(star / each));

  // What the actors have reported so far, and what is drawn of it. The
  // drawn values follow the reported ones smoothly.
  const alive = new Uint8Array(stars);
  const lives = new Uint32Array(stars);
  const told = { heat: new Float32Array(stars), warmth: new Float32Array(stars), mass: new Float32Array(stars), leanX: new Float32Array(stars), leanY: new Float32Array(stars) };
  const drawn = { heat: new Float32Array(stars), warmth: new Float32Array(stars), mass: new Float32Array(stars), leanX: new Float32Array(stars), leanY: new Float32Array(stars) };
  const burstAt = new Float64Array(stars).fill(-1e9);
  const fadedAt = new Float64Array(stars).fill(-1e9);
  const cloud = new Float32Array(clusters);
  const cloudDrawn = new Float32Array(clusters);
  const metals = new Float32Array(clusters);
  const galaxies = VIEW.map((view) => ({ ...view, turn: Math.random() * 6.283, x: 0, y: 0, a: 1, b: 0, c: 0, d: 1, stars: 0, gas: 0, novae: 0, flaredAt: -1e9 }));
  let living = 0;
  let novae = 0;
  let reformed = 0;
  let ready = false;

  let starProgram;
  let glowProgram;
  try {
    starProgram = painter(gl, STAR_VERTEX, STAR_FRAGMENT);
    glowProgram = painter(gl, GLOW_VERTEX, GLOW_FRAGMENT);
  } catch (error) {
    explain(`This browser could not prepare the drawing of the sky: ${error.message}`);
    return;
  }
  const widest = gl.getParameter(gl.ALIASED_POINT_SIZE_RANGE)[1];
  const points = stars + BACKDROP;
  const places = new Float32Array(points * 2);
  const looks = new Float32Array(points * 4).fill(-1);
  const glowPlaces = new Float32Array((clusters + 3) * 2);
  const glows = new Float32Array((clusters + 3) * 4);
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
  let reach = 100;
  let width = 0;
  let height = 0;

  /** Places the three galaxies and the words under them. */
  function fit() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    ratio = Math.min(2, devicePixelRatio || 1);
    canvas.width = marks.width = Math.round(width * ratio);
    canvas.height = marks.height = Math.round(height * ratio);
    gl.viewport(0, 0, canvas.width, canvas.height);

    const stacked = width < height * 0.9;
    reach = stacked ? Math.min(width * 0.42, height * 0.125) : Math.min(width * 0.152, height * 0.3);
    const across = stacked ? [0.5, 0.5, 0.5] : [0.185, 0.5, 0.815];
    const down = stacked ? [0.14, 0.47, 0.8] : [0.6, 0.45, 0.56];
    galaxies.forEach((galaxy, index) => {
      galaxy.x = width * across[index];
      galaxy.y = height * down[index];
      const words = $(`galaxy-${index}`);
      words.hidden = false;
      words.style.left = `${galaxy.x}px`;
      words.style.top = `${galaxy.y + reach * (0.5 + 0.55 * galaxy.tilt) + 6}px`;
    });

    // Far stars that belong to no galaxy and never change.
    for (let far = 0; far < BACKDROP; far += 1) {
      const point = stars + far;
      const roll = (salt) => (Math.imul(far + 11, 0x9e3779b1 + salt * 0x85ebca6b) >>> 8) / 16777216;
      places[point * 2] = roll(1) * width;
      places[point * 2 + 1] = roll(2) * height;
      looks.set([0.05 + 0.3 * roll(3) ** 3, roll(4), 0.5, -1], point * 4);
    }
  }

  /** Takes in everything the actors reported since the last call. */
  function listen(now) {
    const words = field.sightings();
    for (let index = 0; index + 1 < words.length; index += 2) {
      const first = words[index];
      const second = words[index + 1];
      const kind = first >>> 28;
      const who = first & 0xfffff;
      if (kind === 8) {
        ready = true;
      } else if (kind === 6 || kind === 7) {
        const galaxy = galaxies[who];
        if (!galaxy) continue;
        if (kind === 7) galaxy.flaredAt = now;
        else [galaxy.stars, galaxy.gas] = [(second & 0xffff) / 16, (second >>> 16) / 16];
      } else if (kind === 5) {
        if (who >= clusters) continue;
        cloud[who] = (second >>> 16) / 512;
        metals[who] = ((first >>> 20) & 255) / 255;
      } else if (who >= stars) {
        continue;
      } else if (kind === 1) {
        living += alive[who] ? 0 : 1;
        alive[who] = 1;
        reformed += second > 0 ? 1 : 0;
        lives[who] = second + 1;
        drawn.heat[who] = 0;
        drawn.leanX[who] = drawn.leanY[who] = 0;
      } else if (kind === 2) {
        told.mass[who] = (((first >>> 20) & 255) / 255) * 2;
        told.heat[who] = (second & 255) / 255;
        told.warmth[who] = ((second >>> 8) & 255) / 255;
        told.leanX[who] = (((second >>> 16) & 255) / 255) * 2 - 1;
        told.leanY[who] = ((second >>> 24) / 255) * 2 - 1;
      } else if (kind === 3) {
        burstAt[who] = now;
        novae += 1;
        galaxies[galaxyOf(who)].novae += 1;
      } else if (kind === 4) {
        living -= alive[who] ? 1 : 0;
        alive[who] = 0;
        fadedAt[who] = now;
      }
    }
  }

  // The pointer.
  let hovered = -1;
  let kin = [];
  let reached = [];
  let pressed = false;
  let pointerX = 0;
  let pointerY = 0;
  let pouring = 0;

  /** The stars within `radius` pixels of the pointer, nearest first. */
  function near(radius) {
    const found = [];
    for (let star = 0; star < stars; star += 1) {
      const far = Math.hypot(places[star * 2] - pointerX, places[star * 2 + 1] - pointerY);
      if (far <= radius) found.push([far, star]);
    }
    return found.sort((a, b) => a[0] - b[0]).map(([, star]) => star);
  }

  function point(event) {
    const box = canvas.getBoundingClientRect();
    pointerX = event.clientX - box.left;
    pointerY = event.clientY - box.top;
    return near(22)[0] ?? -1;
  }

  function hover(star) {
    if (star === hovered) return;
    hovered = star;
    kin = star < 0 ? [] : Array.from(field.kin(star));
    reached = star < 0 ? [] : Array.from(field.reached(star));
    if (star < 0) $("label").hidden = true;
    else field.inspect(star);
  }

  const brush = () => Math.max(16, grain * reach * 2.2);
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
    $("label-name").textContent = `star-${portrait.star}`;
    $("label-life").textContent = `The ${ordinal(portrait.life + 1)} star to form in this place.`;
    $("label-matter").textContent = `${portrait.mass.toFixed(2)} suns: ${percent(portrait.hydrogen / mass)} hydrogen, ${percent(portrait.helium / mass)} helium, ${percent(portrait.metals / mass)} heavier.`;
    $("label-heat").textContent = `At ${percent(portrait.heat)} of the heat it can take. Hit by ${whole.format(portrait.shocks)} supernovae so far.`;
    $("label-care").textContent = `Shines on ${portrait.neighbours} neighbours. Cluster ${portrait.cluster} restarts its stars ${STRATEGY[portrait.galaxy]}.`;
    $("label-ern").textContent = `This entry is its reply to a message. It answers as ${portrait.name}`;
    const label = $("label");
    label.hidden = false;
    const x = pointerX + 18 + label.offsetWidth > sky.clientWidth ? pointerX - 18 - label.offsetWidth : pointerX + 18;
    const y = Math.min(pointerY + 14, canvas.clientHeight - label.offsetHeight - 8);
    label.style.left = `${Math.max(8, x)}px`;
    label.style.top = `${Math.max(8, y)}px`;
  }

  /** Draws what is not a star: flares, the brush and the hovered star's ties. */
  let marked = false;
  function mark(now) {
    const flaring = galaxies.some((galaxy) => now - galaxy.flaredAt < FLARE_MS);
    const busy = flaring || hovered >= 0 || pressed;
    if (!busy && !marked) return;
    pen.setTransform(ratio, 0, 0, ratio, 0, 0);
    pen.clearRect(0, 0, width, height);
    marked = busy;
    if (!busy) return;

    // A flare leaves the core as a ring and reaches the rim as its
    // heat does.
    for (const galaxy of galaxies) {
      const age = (now - galaxy.flaredAt) / FLARE_MS;
      if (age >= 1) continue;
      pen.save();
      pen.transform(galaxy.a, galaxy.c, galaxy.b, galaxy.d, galaxy.x, galaxy.y);
      pen.beginPath();
      pen.arc(0, 0, Math.max(0.01, age * 1.05), 0, Math.PI * 2);
      pen.restore();
      pen.globalAlpha = 0.8 * (1 - age);
      pen.lineWidth = 1 + 5 * (1 - age);
      pen.strokeStyle = "#ffdf9e";
      pen.stroke();
    }

    if (pressed) {
      pen.globalAlpha = 0.5;
      pen.lineWidth = 1;
      pen.strokeStyle = "#ffdf9e";
      pen.beginPath();
      pen.arc(pointerX, pointerY, brush(), 0, Math.PI * 2);
      pen.stroke();
    }
    if (hovered < 0) return;

    // Lines to the stars it messages, rings on the stars that would form
    // again together with it.
    const [x, y] = [places[hovered * 2], places[hovered * 2 + 1]];
    pen.globalAlpha = 0.38;
    pen.lineWidth = 1;
    pen.strokeStyle = "#a9c6ff";
    pen.beginPath();
    for (const other of reached) {
      pen.moveTo(x, y);
      pen.lineTo(places[other * 2], places[other * 2 + 1]);
    }
    pen.stroke();
    pen.strokeStyle = "#ece6d6";
    for (const star of kin) {
      pen.globalAlpha = star === hovered ? 0.95 : 0.55;
      pen.beginPath();
      pen.arc(places[star * 2], places[star * 2 + 1], star === hovered ? 9 : 6, 0, Math.PI * 2);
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

    // How each galaxy lies on the screen right now.
    for (const galaxy of galaxies) {
      if (!calm) galaxy.turn += galaxy.spin * passed;
      const [cs, ss] = [Math.cos(galaxy.slant), Math.sin(galaxy.slant)];
      const [ct, st] = [Math.cos(galaxy.turn), Math.sin(galaxy.turn)];
      galaxy.a = reach * (cs * ct - ss * galaxy.tilt * st);
      galaxy.b = reach * (-cs * st - ss * galaxy.tilt * ct);
      galaxy.c = reach * (ss * ct + cs * galaxy.tilt * st);
      galaxy.d = reach * (-ss * st + cs * galaxy.tilt * ct);
    }

    const ease = 1 - Math.exp(-passed * 7);
    const sway = grain * 0.85;
    for (let star = 0; star < stars; star += 1) {
      for (const part of ["heat", "warmth", "mass", "leanX", "leanY"]) {
        drawn[part][star] += (told[part][star] - drawn[part][star]) * ease;
      }
      const galaxy = galaxies[galaxyOf(star)];
      const x = home[star * 2] + drawn.leanX[star] * sway;
      const y = home[star * 2 + 1] + drawn.leanY[star] * sway;
      places[star * 2] = galaxy.x + galaxy.a * x + galaxy.b * y;
      places[star * 2 + 1] = galaxy.y + galaxy.c * x + galaxy.d * y;

      const look = star * 4;
      const blast = (now - burstAt[star]) / NOVA_MS;
      if (blast < 1) {
        looks[look] = -1;
        looks[look + 3] = blast;
      } else if (alive[star]) {
        const heat = drawn.heat[star];
        looks[look] = 0.07 + 1.15 * heat ** 1.7;
        looks[look + 1] = drawn.warmth[star];
        looks[look + 2] = 0.55 + 0.75 * Math.min(1.6, drawn.mass[star]);
        looks[look + 3] = -1;
      } else {
        // A star that stopped without exploding dims out.
        const fade = 1 - (now - fadedAt[star]) / FADE_MS;
        looks[look] = fade > 0 ? looks[look] * fade : -1;
        looks[look + 3] = -1;
      }
    }

    // The gas of each cluster: blue while it is as the universe made it,
    // rose once supernovae have enriched it.
    for (let cluster = 0; cluster < clusters; cluster += 1) {
      cloudDrawn[cluster] += (cloud[cluster] - cloudDrawn[cluster]) * ease * 0.4;
      const galaxy = galaxies[Math.min(2, Math.floor((cluster * crowd) / each))];
      const [x, y] = [centre[cluster * 2], centre[cluster * 2 + 1]];
      glowPlaces[cluster * 2] = galaxy.x + galaxy.a * x + galaxy.b * y;
      glowPlaces[cluster * 2 + 1] = galaxy.y + galaxy.c * x + galaxy.d * y;
      const amount = 0.085 * Math.min(1.4, cloudDrawn[cluster] / (crowd * 0.3));
      const rich = Math.min(1, metals[cluster] * 3.2);
      glows.set([amount * (0.25 + 0.95 * rich), amount * (0.5 - 0.3 * rich), amount * (1.25 - 0.6 * rich), 10 + 3 * rich], cluster * 4);
    }
    galaxies.forEach((galaxy, index) => {
      const flare = Math.max(0, 1 - (now - galaxy.flaredAt) / FLARE_MS);
      const at = clusters + index;
      glowPlaces[at * 2] = galaxy.x;
      glowPlaces[at * 2 + 1] = galaxy.y;
      const amount = 0.16 + 0.9 * flare;
      glows.set([amount, amount * 0.86, amount * 0.6, 22 + 30 * flare], at * 4);
    });

    gl.clear(gl.COLOR_BUFFER_BIT);
    const unit = grain * reach;
    for (const [program, count, pairs] of [
      [glowProgram, clusters + 3, [["at", 2, buffers.glowPlaces, glowPlaces], ["glow", 4, buffers.glows, glows]]],
      [starProgram, points, [["at", 2, buffers.places, places], ["look", 4, buffers.looks, looks]]],
    ]) {
      gl.useProgram(program);
      for (const [name, size, buffer, data] of pairs) bind(program, name, size, buffer, data);
      gl.uniform2f(gl.getUniformLocation(program, "view"), width, height);
      gl.uniform1f(gl.getUniformLocation(program, "unit"), unit);
      gl.uniform1f(gl.getUniformLocation(program, "ratio"), ratio);
      gl.uniform1f(gl.getUniformLocation(program, "widest"), widest);
      gl.drawArrays(gl.POINTS, 0, count);
    }

    mark(now);
    requestAnimationFrame(frame);
  }

  // The dials.
  const dials = ["shock", "cooling", "giants", "wind"].map($);
  const spoken = {
    shock: (v) => `${v}% of the limit`,
    cooling: (v) => `${(v / 1000).toFixed(1)} s`,
    giants: (v) => `${v}% of newborns`,
    wind: (v) => `${(v / 10).toFixed(1)}% a beat`,
  };
  const show = () => {
    for (const dial of dials) $(`${dial.id}-out`).textContent = spoken[dial.id](Number(dial.value));
  };
  $("dials").addEventListener("input", () => {
    show();
    field.decree(...dials.map((dial) => Number(dial.value)));
  });
  $("flare-all").addEventListener("click", () => {
    for (let galaxy = 0; galaxy < 3; galaxy += 1) field.flare(galaxy);
  });
  show();

  // The running count, in words.
  let handledBefore = field.handled();
  let countedAt = performance.now();
  let rate = 0;
  function count() {
    const now = performance.now();
    listen(now);
    const handled = field.handled();
    const fresh = ((handled - handledBefore) >>> 0) / ((now - countedAt) / 1000);
    rate = rate === 0 ? fresh : rate * 0.6 + fresh * 0.4;
    handledBefore = handled;
    countedAt = now;

    const trouble = field.trouble();
    if (trouble) {
      explain(`The sky stopped: ${trouble}. Reload the page to start a new one.`);
      return;
    }
    if (!ready) {
      notice.textContent = `Starting ${whole.format(stars)} stars, ${whole.format(clusters)} clusters and 3 galaxy cores. ${whole.format(living)} stars are burning.`;
    } else if (!notice.classList.contains("trouble")) {
      notice.hidden = true;
      $("note").hidden = false;
      $("stars").textContent = whole.format(stars);
      $("clusters").textContent = whole.format(clusters);
      $("rate").textContent = whole.format(Math.round(rate / 10) * 10);
      $("novae").textContent = whole.format(novae);
      $("formed").textContent = whole.format(reformed);
      galaxies.forEach((galaxy, index) => {
        $(`count-${index}`).textContent = `${whole.format(Math.round(galaxy.stars))} suns in stars, ${whole.format(Math.round(galaxy.gas))} in gas. ${whole.format(galaxy.novae)} supernovae.`;
      });
    }
    if (hovered >= 0) field.inspect(hovered);
  }

  fit();
  new ResizeObserver(fit).observe(canvas);
  // A hidden tab gets no frames, but the actors keep reporting.
  setInterval(count, 400);
  count();
  requestAnimationFrame(frame);
}

open();
