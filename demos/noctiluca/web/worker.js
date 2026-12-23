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

function lookAtWater() {
  for (let flow = spring.flow(); flow; flow = spring.flow()) {
    for (const port of ports) port.postMessage({ beat: beats, flow });
    beats += 1;
  }
}

function lookAtShoal() {
  if (!shoal.ready()) return;
  if (working === null) {
    working = heard.shift() ?? null;
    if (working) shoal.carry(working.flow);
    return;
  }
  const legs = shoal.legs();
  if (!legs) return;
  const { beat } = working;
  working = heard.shift() ?? null;
  if (working) shoal.carry(working.flow);
  postMessage({ beat, legs, handled: shoal.handled(), memory: memory.buffer.byteLength }, [legs.buffer]);
}

addEventListener("message", async ({ data }) => {
  try {
    if (data.pushes) {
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
