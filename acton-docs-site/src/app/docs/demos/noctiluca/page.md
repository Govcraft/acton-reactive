---
title: 'Noctiluca: steady load'
nextjs:
  metadata:
    title: 'Noctiluca: a million actors in a browser tab'
    description: A glowing sea in which every speck is an Acton actor. A million of them stay alive in one browser tab and handle millions of messages a second.
---

Every speck in this sea is an actor, and a million of them drift in one browser tab. They stay for as long as the page is open, and handle millions of messages a second. {% .lead %}

{% demo name="noctiluca" title="Noctiluca" alt="Threads of glowing blue specks on black. They wind around slow eddies and turn white where many meet." /%}

{% callout type="note" title="It uses a lot of your computer" %}
The page starts with as many specks as your processor and memory allow. A
million need 15 threads, and take about 1.2 GB for the actors alone. Choose
fewer with the **Specks** slider. Closing the page frees everything.
{% /callout %}

## What to look for

- **Stir the water.** Move the pointer through it. The water takes up the
  speed of your hand, and the specks flash where it shears them. The sea
  sparkle, *Noctiluca scintillans*, does the same in a breaking wave.
- **Watch the messages.** Their number rises while you stir and falls as
  the water calms down, because only a speck whose way changes hears of it.
- **Leave it running.** The stars of [Starburst](/docs/demos/starburst)
  merge until few are left. Here nobody leaves, so the load stays.

## How a million actors keep up

**An actor hears only what it can't know.** A speck knows where it is, how
fast it drifts and how that changes, so it finds its own way. Eight times
a second a grid compares the way of each speck with the water. It
sends a message to those that the water now takes elsewhere, which is fewer
than half of them while the water is calm.

**The specks leave their course on a board.** The grid reads it there
instead of asking a million actors. The page reads the same board, and the
graphics card works out where each speck is in every frame.

**Actors act while they are still in the cache.** A grid sends 64 messages
and then lets those actors run before it goes on. Sending all messages
first took a fifth longer, because every actor had to come from main memory
twice.

**They share one table of handlers.** All specks follow one `Behavior`, so
a speck with its mailbox takes little more than a kilobyte. None of them is
supervised, since a speck has nothing that could fail.

**The sea is split between Web Workers.** Twelve hold the specks and one
the water, each with an Acton runtime of its own. The water follows the
Navier-Stokes equations on a grid of up to 512 by 256 points.

To run your own actors in a page, start with
[Browser and Node](/docs/advanced/browser). The source is in
[`demos/noctiluca`](https://github.com/govcraft/acton-reactive/tree/main/demos/noctiluca).
