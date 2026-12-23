# Noctiluca

A glowing sea in a web page, in which every speck is an Acton actor. A
million of them drift in one browser tab, with no server, and stay there
for as long as the page is open.

```shell
make noctiluca
```

Run that in the repository root and open <http://localhost:8791>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3. A browser will not load WebAssembly from a `file:` address, so
the page has to come from the local server the command starts.

## What you are looking at

The specks are named after the sea sparkle, *Noctiluca scintillans*, a
single cell that flashes blue when moving water shears it.

| On the page | In the code |
|---|---|
| A speck | One `Drifter` actor. Its state is its course and its glow |
| The water | One `Sea` actor, which solves the Navier-Stokes equations |
| A speck turning | A `Swept` message from a `Grid` actor, one for each worker |
| Your hand in the water | A push that goes to the `Sea` with the next beat |

A speck knows its speed and how that changes, so it goes on by itself. It
writes its course on a board that it shares with the grid and the page.
Eight times a second the water says how it flows. The grid then compares
every course with that, and sends a message only to the specks that are
about to stray from the water or have to flash. That is some 40 in 100 of
them, and more while you stir.

A speck is a little heavier than water, so eddies throw it out and it
gathers in threads between them. It glows when it is sheared, and has 42%
of that light left after a second.

## The parts of a beat

1. The page asks the water to go on, and hands over what the pointer did.
2. The water takes two steps and sends its flow to twelve workers.
3. The grid in each worker reads the board and tells the specks that need
   it, 64 at a time. Those act before it tells the next, while they are
   still in the cache of the processor.
4. Once all of them have turned, the worker sends the board to the page.
5. The page draws. It uses the same equation as the actors to place each
   speck in each frame, so nothing jumps between two beats.

The page keeps two beats in hand. If one comes late all the same, it keeps
one more from then on, up to four.

## Things to try

- Stir slowly, and then fast. Only strong shear makes a speck flash.
- Move the **Specks** slider, which starts a new sea with that many actors.
- Add `?stats` to the address. A table then says every ten seconds how long
  each part of a beat takes, and how many frames had to wait.
- Add `?beats=4` to have the water speak four times a second, or any other
  number up to 16.

## How it is built

| File | Holds |
|---|---|
| `src/speck.rs` | The course of a speck, how it turns and how it glows |
| `src/flow.rs` | What a speck feels at a place, and whether it has to hear of it |
| `src/water.rs` | The water: carried along by itself, then made free of squeezing by a Fourier transform |
| `src/engine.rs` | The actors, and the board |
| `src/page.rs` | The calls the page makes, through `wasm-bindgen` |
| `web/` | The page. It draws what the actors report and decides nothing |

Everything outside `engine.rs` and `page.rs` is plain arithmetic, tested
without a clock or an actor. One test holds the water against the eddies
of Taylor and Green, for which the equations have an exact solution.

```shell
cargo nextest run --manifest-path demos/noctiluca/Cargo.toml
```

## Limits

- A million specks need 15 threads: twelve workers, the water, the page
  and one to spare. With fewer, the page starts with fewer specks.
- They take about 1.2 GB in the workers. On a desktop with 24 cores the
  page shows 60 frames a second at 1920 by 1080. At 4K a graphics chip
  inside the processor may not manage as many.
- The specks do not push back on the water, and do not meet each other.
- What leaves the sea on one side comes back on the other.
- The page draws with WebGL 2.
- The typeface in `web/fonts` is under the SIL Open Font License. Its
  license sits beside it.
