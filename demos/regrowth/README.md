# Regrowth

Three living tissues in a web page, one for each supervision strategy.
They glow on black as they would under a fluorescence microscope. Every
cell is an actor, thousands in each tissue. Hurt one and watch which
others are started again.

```shell
make regrowth
```

Run that in the repository root and open <http://localhost:8789>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3. The page draws with WebGL 2.

## What you are looking at

| Tissue | Strategy | Why it fits |
|---|---|---|
| The lining of a gut | `OneForOne` | Each cell works for itself. The gut [renews its lining](https://pubmed.ncbi.nlm.nih.gov/25428410/) cell by cell |
| Cells of a fruit fly that will become sperm | `OneForAll` | Each group is joined and ripens in step. When a group is badly damaged, [all of it dies](https://elifesciences.org/articles/27960) |
| Nerve fibres in the skin | `RestForOne` | What lies beyond a cut lived on what came through there. It [breaks up, and the fibre can regrow](https://pubmed.ncbi.nlm.nih.gov/21041367/) from what is left |

Each tissue has its own actor system, which starts when you first open the
tissue. Its supervisors form a tree:

```text
gut                  one for one
└── villus           one for one, a ring of cells

testis               one for one
└── cyst             one for all, 16 cells

nerve                one for one
└── fibre            rest for one, its segments from the cell body on
    └── fork         one for one
        └── branch   rest for one, with forks of its own
```

A fork starts after the segments that lead to it, so a cut before the fork
takes it too. The branches of a fork get by without each other. At each
fork one branch carries the fibre on under the same supervisor, so a fibre
can fork far more often than supervisors can nest.

| On the page | In the code |
|---|---|
| A cell that you hurt | A `Wound` message. The cell stops itself, because a panic would end the whole WebAssembly module |
| The pause before anything grows back | The backoff of the supervisor's `RestartLimiterConfig` |
| A cell that grows | A `Grow` message from its supervisor, once it has what it needs: nothing, all the others of its group, or the segment before it |
| A small cell full of light | A new one. A restart begins again from the blueprint, with no state |
| A group that gives up | A fourth failure of the same cell within a minute. The supervisor above gets `SupervisionEscalated` and stops the group. Its own supervision then starts the group again |
| What lights up under the pointer | What a wound there would stop |

The page shows what the actors report. The blurred cells further back are
actors too. A group stops within milliseconds, and the page lets its cells
take a second or two to fall apart so that you can see it.

It simplifies the biology. Here one hurt cell is enough to end its
group of sixteen. The regrown fibre takes the same path as the
old one, which a real one needn't. The colours are dyes that tell groups
or parts of a cell apart.

## How the code is laid out

- [`src/growth.rs`](src/growth.rs) has the rules, as plain functions: how
  the cells are grouped and when one may grow.
- [`src/tissue.rs`](src/tissue.rs) has the actors.
- [`src/page.rs`](src/page.rs) is what JavaScript calls.
- [`tests/tissues.rs`](tests/tissues.rs) and
  [`tests/nerve.rs`](tests/nerve.rs) hurt cells of each tissue on this
  machine and check which others stop and start.
- [`web/main.js`](web/main.js) starts the tissues and listens to them and
  to you.
- [`web/gut.js`](web/gut.js) and [`web/cysts.js`](web/cysts.js) place and
  draw their cells. For the nerve, [`web/arbor.js`](web/arbor.js) grows the
  fibres and [`web/fibres.js`](web/fibres.js) draws them.
- [`web/microscope.js`](web/microscope.js) is the light that all three
  share.
