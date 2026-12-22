# Starburst

A night sky in a web page, in which every star is an Acton actor. Up to
12,000 of them run in one browser tab, with no server and no threads.

```shell
make starburst
```

Run that in the repository root and open <http://localhost:8787>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3. A browser will not load WebAssembly from a `file:` address, so
the page has to come from the local server the command starts.

## What you are looking at

Each star is a managed actor. Its state holds where it is, how fast it
moves and what it is made of, and nobody else can change that. It tells
its neighbours how hard it pulls, and moves by the pulls it is told
about. Clusters, orbits and galaxies come out of that. No code lays them
out.

| On the page | In the code |
|---|---|
| A star | One `Star` actor, supervised by the sky or by a cluster |
| A cluster or galaxy | One `Region` actor. The sky is a `Region` too |
| Stars drawn to each other | `Shine` messages between neighbours, and an `Around` message from the region with the pull of all the rest |
| Two stars becoming one | One sends the other all it has in an `Absorb` message and stops. The other adds it with `+=` |
| A nova or supernova | The star stops, and its shock and matter go out as messages |
| A star forming again | Its cluster restarts it from a blueprint, of the gas that is left |
| The label beside the pointer | The star's reply to an `ask` |

A cluster begins where eight stars have fallen together. The sky starts
an actor for it and the stars move in under its supervision. A star that
gets away from its cluster is the sky's again.

Every star keeps its own radius, luminosity and temperature, and works
them out anew when its mass or its heat changes. Its light grows with the
power of 3.5 of its mass, so a light star is a dim red one and a heavy
star a bright blue one that burns out first. Point at a star to read them.

A star burns only the hydrogen in its core, some two fifths of it. When
that is gone it swells up as a red giant. Its surface cools to a deep red,
and yet it gives off far more light than before, because it is so large.
A light one then lets its outer layers drift off as a shell of gas. Most
shells stay small, a few grow eight times as large, and one whose star
turned fast is laced up in the middle like an hourglass. A heavy one
explodes. Either leaves its dead core behind as a white dwarf.

Every star keeps count of what it has burned, because the mass of its dead
core decides whether it goes supernova. Below 1.4 suns, the Chandrasekhar
limit, the core carries itself and the explosion is a nova. From there on
the core collapses. That takes a star of some eight suns, so fewer than
one explosion in ten is a supernova. It reaches further, pushes the stars
around it harder and leaves a neutron star, or a singularity if the core
weighs more than 2.2 suns. A white dwarf that meets a star becomes the
core of that star. One that grows to 1.4 suns explodes and leaves nothing.

A singularity is as wide on the page as the Schwarzschild
radius of its mass, so one of twice the mass is twice as wide. It gives
off no light. Its disc shines only while there are stars in it, and the
more at a time the brighter. It tears a star apart first, a wide one further
out than a small dense one, and half of the gas gets away to form new
ones.

Most stars do not fall in. Those that move sideways fast enough go round
the singularity, the closer the faster. The singularity itself is slowed by
the dark matter it moves through, the more the heavier it is, and so the
heaviest one sinks to the middle of the sky. The gas of a cluster keeps the way
it turns, so the stars that form of it go round together, and in time a
cluster becomes a disc.

The gas of a supernova has the colours that real gas has at its
temperature. For the first seconds it is so dense that it glows the way a
star does: blue-white, then white, gold and orange. Once it is thin, each
element shines in a colour of its own while the heat for it lasts. Calcium
is violet where the gas is hottest, oxygen is teal, hydrogen red, and sulphur a deep red that goes out last. The ultraviolet
that such gas gives off most of is left out, as no eye can see it. Dense
threads cool before the rest, so one cloud shows several colours at once.
Heavy stars forge more oxygen than light ones and leave more teal. A white
dwarf has no hydrogen left to glow red, so its gas stays gold and orange.

## Things to try

- Look closely at a singularity as it drifts. It bends the light of what
  lies behind it: stars stretch into arcs around it, and one right behind
  it becomes a ring.
- Wait a minute. Clusters merge into galaxies, and a singularity of
  hundreds of suns settles in the middle of some of them.
- Hold the pointer on a star to pour heat into it until it explodes.
- Choose **One for all**, which starts the same sky over. Now every
  explosion makes its whole cluster form again.
- Move the **Stars** slider, which starts a new sky with that many
  actors. A sky with more stars is larger, not more crowded.
- Point at a star to ask it for its mass, its elements and its
  supervisor.

## How it is built

| File | Holds |
|---|---|
| `src/matter.rs` | What stars are made of. Matter moves and is never made or lost |
| `src/space.rs` | Gravity, orbits, and what counts as a cluster |
| `src/stellar.rs` | How a star heats, cools and ends |
| `src/engine.rs` | The actors: stars and the regions that supervise them |
| `src/page.rs` | The calls the page makes, through `wasm-bindgen` |
| `web/` | The page. It draws what the actors report and decides nothing |

Everything outside `engine.rs` and `page.rs` is plain arithmetic, tested
without a clock or an actor. The actors compile for any target.
`tests/cosmos.rs` runs whole skies on a native runtime. It checks that
stars attract each other, that each supervision strategy restarts the
right ones, and that a busy sky still holds all its matter.

```shell
cargo nextest run --manifest-path demos/starburst/Cargo.toml
```

To see how a change plays out without a page, run a sky in the terminal.
This one lasts 15 rounds of two seconds:

```shell
cd demos/starburst
cargo run --release --example observatory -- 15 4800
```

## Limits

- The laws are real and the numbers are not. Light is slow and stars are
  few, so that a galaxy forms in a minute.
- The sky is twice as wide and twice as high as the screen, which shows
  the middle of it. It has edges, and what reaches them bounces off out of
  sight. Space expands just enough to keep an evenly filled sky from
  falling into its middle, and a wide halo of dark matter gently pulls back
  what flies off.
- A panic aborts a WebAssembly module, so a supernova stops the star's
  actor instead of making it panic. Its supervisor restarts it either way.
- The page draws with WebGL and needs a browser that has it switched on.
- The typefaces in `web/fonts` are Bodoni Moda and Instrument Sans, both
  under the SIL Open Font License. Their licenses sit beside them.
