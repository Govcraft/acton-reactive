# Regrowth

Three living tissues in a web page, one for each supervision strategy.
Every cell is an actor, thousands in all. Cut through them and watch
which others are started again.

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
| Germ cells of a male fruit fly | `OneForAll` | Each group is joined by bridges and ripens in step. When some of it is badly damaged, [the whole group dies](https://elifesciences.org/articles/27960) |
| The arm of a salamander | `RestForOne` | It regrows [what lay beyond the cut](https://pmc.ncbi.nlm.nih.gov/articles/PMC9248832/figure/PIBREGA040899F2) and nothing nearer the body |

The supervisors form a tree:

```text
slide                one for one
├── gut              one for one
│   └── villus       one for one, a ring of cells
├── testis           one for one
│   └── cyst         one for all, 16 cells
└── arm              rest for one, its cells from the shoulder on
    └── hand         one for one
        └── finger   rest for one, its cells from the hand on
```

The hand is the last child of the arm, so any cut through the arm takes
it too. The fingers get by without each other, so a cut finger costs no
other one.

| On the page | In the code |
|---|---|
| A cell that you hurt | A `Wound` message. The cell stops itself, because a panic would end the whole WebAssembly module |
| The pause before anything grows back | The backoff of the supervisor's `RestartLimiterConfig` |
| A cell that grows | A `Grow` message from its supervisor, once it has what it needs: nothing, all the others of its group, or the cells before it |
| A pale cell | A new one. A restart begins again from the blueprint, with no state |
| A group that gives up | A fourth failure of the same cell within a minute. The supervisor above gets `SupervisionEscalated` and stops the group. Its own supervision then starts the group again |

The page only shows what the actors report. A group stops within
milliseconds, so the page spreads that out, in the order in which its
cells stopped.

It simplifies the biology in one place. The arm grows strictly outwards,
as children started in order would. A real limb doesn't lay down its
parts quite so much in turn.

## How the code is laid out

- [`src/growth.rs`](src/growth.rs) has the rules, as plain functions: how
  the cells are grouped and when one may grow.
- [`src/tissue.rs`](src/tissue.rs) has the actors.
- [`src/page.rs`](src/page.rs) is what JavaScript calls.
- [`tests/tissues.rs`](tests/tissues.rs) hurts cells of each tissue on this
  machine and checks which others stop and start.
- [`web/layout.js`](web/layout.js) places the cells and
  [`web/stain.js`](web/stain.js) draws them.
