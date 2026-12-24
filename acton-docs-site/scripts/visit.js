// Counts visits to a demo in Govcraft Pulse. build-demos.py puts this in the
// copy of each demo that the docs site serves, next to the tracker itself. A
// demo that is served alone has neither.
//
// A demo tells what happens to it with a "demo" event on the window. This
// passes on the little that is worth counting, and never what the pointer does.

const { demo } = document.currentScript.dataset;
const tracker = document.getElementById("pulse");

/**
 * Sends it now, or once the tracker is there. If it is blocked, never. The
 * name begins with the demo, because Pulse lists events by name alone.
 */
const send = (what, data) => {
  const track = () => window.umami?.track(`${demo}-${what}`, { demo, ...data });
  if (window.umami) track();
  else tracker.addEventListener("load", track, { once: true });
};

let [started, failed, used] = [false, false, false];

addEventListener("demo", ({ detail: { what, ...more } }) => {
  if (what === "started") {
    // Whoever chooses another number of actors starts it again.
    if (started) send("restarted", more);
    else send("started", { ...more, seconds: Math.round(performance.now() / 100) / 10 });
    started = true;
  } else if (what === "failed") {
    // Every worker may tell of the same trouble, again and again.
    if (!failed) send("failed", { reason: String(more.reason).slice(0, 200) });
    failed = true;
  } else if (what === "used") {
    // Each demo knows what using it means. Once says enough.
    if (!used) send("used");
    used = true;
  } else {
    send(what, more);
  }
});

// How long the demo was in sight, each time it goes out of sight. That is the
// last thing a browser reliably tells before it closes a page.
let since = document.visibilityState === "visible" ? performance.now() : null;
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") {
    since = performance.now();
  } else if (since !== null) {
    const seconds = Math.round((performance.now() - since) / 1000);
    since = null;
    if (seconds > 0) send("watched", { seconds });
  }
});
