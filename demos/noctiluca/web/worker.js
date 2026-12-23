// One worker of the sea: a whole actor system of its own. One of them is the
// water. Each of the others is a grid with its share of the specks, and hears
// from the water directly.

import init, { Shoal, Spring } from "./pkg/noctiluca.js";

/** How often to look whether the actors have finished a beat. */
const LOOK_MS = 4;

let memory;
let spring = null;
let shoal = null;
// The water writes to all of these. A shoal reads from one.
let ports = [];
// Flows that the shoal has not begun to work on, by the number of the beat.
const heard = [];
let working = null;
let beats = 0;
// When the water was asked for each beat that it still owes.
const asked = [];

/** The time on a clock that all workers and the page share. */
const clock = () => performance.timeOrigin + performance.now();

function lookAtWater() {
  for (let flow = spring.flow(); flow; flow = spring.flow()) {
    for (const port of ports) port.postMessage({ beat: beats, flow, times: [asked[0], clock()] });
    beats += 1;
    asked.shift();
  }
}

/** Tells the grid of the next flow, if there is one. */
function begin() {
  working = heard.shift() ?? null;
  if (!working) return;
  working.times.push(clock());
  shoal.carry(working.flow);
}

function lookAtShoal() {
  if (!shoal.ready()) return;
  if (working === null) {
    begin();
    return;
  }
  const courses = shoal.courses();
  if (!courses) return;
  const { beat, times } = working;
  times.push(clock());
  begin();
  postMessage({ beat, times, courses, handled: shoal.handled(), memory: memory.buffer.byteLength }, [courses.buffer]);
}

addEventListener("message", async ({ data }) => {
  try {
    if (data.pushes) {
      asked.push(clock());
      spring.onward(data.pushes);
      return;
    }
    ({ memory } = await init({ module_or_path: data.module }));
    ports = data.ports;
    if (data.spring) {
      spring = new Spring(...data.spring);
      setInterval(lookAtWater, LOOK_MS);
      postMessage({ ready: true });
    } else {
      shoal = new Shoal(...data.shoal);
      ports[0].onmessage = ({ data: flow }) => heard.push(flow);
      const waiting = setInterval(() => {
        if (!shoal.ready()) return;
        clearInterval(waiting);
        setInterval(lookAtShoal, LOOK_MS);
        postMessage({ ready: true, memory: memory.buffer.byteLength });
      }, 20);
    }
  } catch (error) {
    postMessage({ trouble: error.message });
  }
});
