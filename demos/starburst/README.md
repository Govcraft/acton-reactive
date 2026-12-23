# Starburst

A night sky in a web page, in which every star is an Acton actor. Up to
500,000 of them start in one browser tab, with no server.

```shell
make starburst
```

Run that in the repository root and open <http://localhost:8787>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3. A browser will not load WebAssembly from a `file:` address, so
the page has to come from the local server the command starts.

## What you are looking at

Each star is a managed actor. Its state holds where it is, how fast it
moves and what it is made of, and nobody else can change that. It feels
the pull of all the others, works out which way that takes it, and lays
out a feeler: the way it will take until it looks again. Where the pull
changes quickly it looks often, and in empty space it coasts. Clusters,
orbits and galaxies come out of that. No code lays them out.

No star asks which others are near. The feelers are marks that stars
leave with their region. The region adds them up to one field, in which a
distant crowd pulls as a single mass, and holds them against each other.
Where two cross, it knows which stars will meet and when, and tells them.

| On the page | In the code |
|---|---|
| A star | One `Star` actor, supervised by the sky or by a cluster |
| A cluster or galaxy | One `Region` actor. The sky is a `Region` too |
| The way a star will take | A `Where` message to its region, which is its mark there |
| Stars drawn to each other | The field a region adds up from all marks and shares with its stars |
| Two stars about to meet | A `Fuse` message from the region to one of them |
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

## A sky in several workers

A browser gives each thread one core, and 500,000 stars need more than
that. So the page divides the sky into as many as twelve patches and gives
each a Web Worker with an actor system of its own. Six are enough for all
500,000. With more, the stars react sooner and the galaxies form earlier.

In each of those a ferry actor stands for every other patch. A star that
crosses the edge moves to the ferry the way it would move to a cluster,
and the ferry sends it across as a letter. The other side starts it again
with all that it was. Every 0.4 seconds the patches also tell each other
what they look like: near stars one by one, distant ones as crowds. So
stars feel, meet and orbit each other across the edges. The edges move
once a second towards the busier side, so that no worker has much more to
do than another.

The page starts with fewer stars on a computer with fewer cores or less
memory. It asks for 8 threads and 4 GB to start with all 500,000.

## Things to try

- Look closely at a singularity as it drifts. It bends the light of what
  lies behind it: stars stretch into arcs around it, and one right behind
  it becomes a ring.
- Wait a minute. Clusters merge into galaxies, and a singularity of
  hundreds of suns settles in the middle of some of them.
- Hold the pointer on a star to pour heat into it until it explodes.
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
| `src/flight.rs` | The way a star takes, and how far ahead it can say so |
| `src/marks.rs` | The field of all stars, and whose ways cross |
| `src/patch.rs` | How a sky is divided between workers |
| `src/engine/` | The actors: stars, the regions that supervise them, and the ferries between workers |
| `src/page.rs` | The calls the page makes, through `wasm-bindgen` |
| `web/` | The page. It draws what the actors report and decides nothing |

Everything outside `engine/` and `page.rs` is plain arithmetic, tested
without a clock or an actor. The actors compile for any target.
`tests/cosmos.rs` runs whole skies on a native runtime. It checks that
stars attract each other, that a cluster restarts the star that exploded
and no other, and that a busy sky still holds all its matter.
`tests/patches.rs` does the same for a sky that two hosts share.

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
- The sky is much larger than the screen, which shows the middle of it. Of
  500,000 stars about 12,000 begin in view. The sky has edges, and what
  reaches them bounces off out of sight. Space expands just enough to keep
  an evenly filled sky from falling into its middle, and a wide halo of
  dark matter gently pulls back what flies off.
- Real stars hardly ever run into each other. In a flat sky their ways
  cross all the time, so far more of them become one here, and every time
  the star that is left flares up. Of 500,000 stars about 370,000 are
  left after five seconds and about 40,000 after a minute.
- While all 500,000 are there, some of them look where they go later than
  they meant to. On a desktop with 24 cores that is over within ten
  seconds. With 8 slower ones it goes on for longer than half a minute, and
  a star jumps now and then.
- 500,000 stars take about 1.5 GB in the workers, some 3 KB for each star
  with its actor, and the page itself takes more. A browser never gets that back from a worker, however few stars are
  left.
- A panic aborts a WebAssembly module, so a supernova stops the star's
  actor instead of making it panic. Its supervisor restarts it either way.
- The page draws with WebGL and needs a browser that has it switched on.
- The typefaces in `web/fonts` are Bodoni Moda and Instrument Sans, both
  under the SIL Open Font License. Their licenses sit beside them.
