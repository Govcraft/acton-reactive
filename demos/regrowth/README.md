# Regrowth

Three living tissues in a web page, one for each supervision strategy.
Hurt a part and watch which others are started again.

```shell
make regrowth
```

Run that in the repository root and open <http://localhost:8789>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3.

## What you are looking at

| Tissue | Strategy | Why it fits |
|---|---|---|
| The lining of a gut | `OneForOne` | Each cell works for itself. The gut [renews its lining](https://pubmed.ncbi.nlm.nih.gov/25428410/) cell by cell |
| Germ cells of a male fruit fly | `OneForAll` | They are joined by bridges and ripen in step. When some are badly damaged, [the whole group dies](https://elifesciences.org/articles/27960) |
| The arm of a salamander | `RestForOne` | It regrows [what lay beyond the cut](https://pmc.ncbi.nlm.nih.gov/articles/PMC9248832/figure/PIBREGA040899F2) and nothing nearer the body |

Each tissue is an actor that supervises eight others, started in the
order of their numbers. The three run the same code. They differ in
their `SupervisionStrategy`, and in what a part needs before it can grow:
nothing, all the others, or the one before it.

| On the page | In the code |
|---|---|
| A part that you hurt | A `Wound` message. The part stops itself, because a panic would end the whole WebAssembly module |
| The pause before anything grows back | The backoff of the supervisor's `RestartLimiterConfig` |
| A part that grows | A `Grow` message from its tissue, once it has what it needs |
| The seconds under a number | How long that actor has lived. A restart begins again from its blueprint, with no state |
| A tissue that gives up | A fourth failure of the same part within a minute. The slide gets `SupervisionEscalated`, stops the tissue, and restarts it as a supervised child of its own |

The page only shows what the actors report. Actors in a group stop within
a fraction of a millisecond, so it spreads that out, in the order in which
they stopped.

It simplifies the biology in one place. A part of the arm grows once the
one before it is finished, as children started in order would. A real
limb doesn't lay down its parts strictly in turn.

## How the code is laid out

- [`src/growth.rs`](src/growth.rs) has the rules, as plain functions: the
  strategy of each tissue and when a cell may grow.
- [`src/tissue.rs`](src/tissue.rs) has the actors.
- [`src/page.rs`](src/page.rs) is what JavaScript calls.
- [`tests/tissues.rs`](tests/tissues.rs) hurts a cell of each tissue on
  this machine and checks which others stop and start.
- [`web`](web) draws it.
