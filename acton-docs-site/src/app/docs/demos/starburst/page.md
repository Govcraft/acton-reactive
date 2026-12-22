---
title: 'Starburst: scale'
nextjs:
  metadata:
    title: 'Starburst: up to 500,000 actors in a browser tab'
    description: A night sky in which every star is an Acton actor with its own state. Up to 500,000 of them run in one browser tab.
---

Every star in this sky is an actor that runs in your browser. It owns its mass, its heat and its path, and no other code can change them. {% .lead %}

{% demo name="starburst" title="Starburst" alt="A black sky full of stars in white, blue and orange. Many have gathered into clusters, and clouds of coloured gas glow between them." /%}

{% callout type="note" title="It uses a lot of your computer" %}
The page starts with as many stars as your processor and memory allow. All
500,000 need 22 threads, and take about 1.5 GB for the actors alone. Choose
fewer with the **Stars** slider. Closing the page frees everything.
{% /callout %}

## What to look for

- **Clusters form by themselves.** Stars feel each other's pull and fall
  together. Where eight have met, the sky starts a supervisor and the stars
  move in under it.
- **Stars merge and end.** Two that meet become one, which has the mass of
  both. A heavy one burns out, swells into a red giant and explodes. Its
  cluster starts a new star from the gas that is left.
- **Black holes grow.** Each is as wide as its mass demands, and bends the
  light of what lies behind it.
- **Any star answers you.** Point at one, and the page asks its actor for
  its mass, temperature and supervisor.

## How so many actors fit

**No star asks who is near.** Each one leaves its region a mark of the path
it will take. The region adds the marks up to one field of gravity, and
finds the paths that cross. Work grows with the number of stars, and not
with the number of pairs.

**Actors sleep until something changes.** In empty space a star coasts and
looks around rarely. Near a black hole it looks often.

**The sky is split between Web Workers.** A browser gives each worker one
core, so the page starts as many as sixteen. Each has an Acton runtime of
its own. A star that crosses an edge stops in one worker, travels as a
message and starts again in the next with all its state.

**An actor is small.** A star, its mailbox and its supervision together take
some 3 KB.

To run your own actors in a page, start with
[Browser and Node](/docs/advanced/browser). The source is in
[`demos/starburst`](https://github.com/govcraft/acton-reactive/tree/main/demos/starburst).
