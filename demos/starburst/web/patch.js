// One worker of the sky: a whole actor system of its own that looks after
// one patch. The page passes on what is meant for the other patches.

import init, { Field, Likeness } from "./pkg/starburst.js";

/** How long to collect what the actors report before the page gets it. */
const BATCH_MS = 16;

/** The answer of a star as a plain object, which can be sent. */
function plain(likeness) {
  const fields = Object.entries(Object.getOwnPropertyDescriptors(Likeness.prototype));
  const said = Object.fromEntries(fields.filter(([, field]) => field.get).map(([name]) => [name, likeness[name]]));
  likeness.free();
  return said;
}

let field = null;
// What the page wants before there is a field.
const waiting = [];

function obey({ letters, borders, heat, inspect }) {
  if (borders) field.divide(borders);
  for (const letter of letters ?? []) field.deliver(letter);
  if (heat) field.heat(heat.stars, heat.percent);
  if (inspect !== undefined) field.inspect(inspect);
}

function report(memory) {
  const words = field.sightings();
  const letters = [];
  for (let letter = field.letter(); letter; letter = field.letter()) letters.push(letter);
  const portrait = field.portrait();
  const news = {
    words,
    // Each begins with the number of the patch it is for.
    letters,
    handled: field.handled(),
    punctuality: field.punctuality(),
    memory: memory.buffer.byteLength,
    portrait: portrait && plain(portrait),
    trouble: field.trouble(),
  };
  postMessage(news, [words.buffer, ...letters.map((letter) => letter.buffer)]);
}

addEventListener("message", async ({ data }) => {
  if (!data.open) {
    if (field) obey(data);
    else waiting.push(data);
    return;
  }
  try {
    const { memory } = await init({ module_or_path: data.module });
    field = new Field(...data.open);
    for (const order of waiting.splice(0)) obey(order);
    setInterval(report, BATCH_MS, memory);
  } catch (error) {
    postMessage({ trouble: error.message });
  }
});
