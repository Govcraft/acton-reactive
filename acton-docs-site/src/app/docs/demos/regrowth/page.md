---
title: 'Regrowth: supervision'
nextjs:
  metadata:
    title: 'Regrowth: supervision strategies in living tissue'
    description: Hurt a cell and watch which others a supervisor restarts. Every cell is an Acton actor that runs in your browser.
---

Every cell in these three tissues is an actor. Click one to hurt it, and its supervisor starts it again. Which others start again with it depends on the supervision strategy. {% .lead %}

{% demo name="regrowth" title="Regrowth" alt="Nerve fibres that glow green, blue and red on black. They branch as they cross the window." /%}

## Three tissues, three strategies

| Tissue | What a hurt cell takes with it | Strategy |
| --- | --- | --- |
| [Lining of a gut](/demos/regrowth/index.html#one-for-one) | Nothing. Each cell works for itself | `OneForOne` |
| [Cells that will become sperm](/demos/regrowth/index.html#one-for-all) | Its whole group of sixteen, which ripens in step | `OneForAll` |
| [Nerve fibre](/demos/regrowth/index.html#rest-for-one) | Everything beyond the cut, which lived on what came through there | `RestForOne` |

Move the pointer over a tissue without clicking. What lights up is what a
wound there would stop.

## Choose a strategy for your own actors

Ask what the other children can still do when one of them is gone.

- **They carry on.** Use `OneForOne`. Most workers, sessions and
  connections are like this.
- **They hold state that no longer matches.** Use `OneForAll`. A leader
  and the followers that agreed on it have to begin again together.
- **Only those that came later are cut off.** Use `RestForOne`. In a
  pipeline each stage needs the one before it.

You name the strategy when you create the supervisor, and the program
doesn't compile without one:

```rust
let nerve = app.new_supervisor::<Nerve>(SupervisionStrategy::RestForOne);
```

[Supervision basics](/docs/core-concepts/supervision-basics) has the rest of
the code.

## Make a supervisor give up

Hurt the same cell four times within a minute. Three restarts are all that
its supervisor allows, so it gives up on the cell and stops itself with
every cell it looks after. The supervisor above replaces the whole group.

That takes two settings, a restart limit and an escalation. See
[restart limits and escalation](/docs/core-concepts/supervision-basics#restart-limits-and-escalation).

## Where it departs from biology

Real tissue is tougher. A fruit fly gives up a group of sixteen only when it
is badly damaged, and a nerve fibre that grows back needn't take its old
path. The page links to the studies behind each tissue.

The source is in
[`demos/regrowth`](https://github.com/govcraft/acton-reactive/tree/main/demos/regrowth).
