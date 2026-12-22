# Fireflies

A web page in which every light is an Acton actor. A few thousand of them
run in one browser tab, with no server and no threads.

```shell
make fireflies
```

Run that in the repository root and open <http://localhost:8787>. The
command needs the `wasm32-unknown-unknown` target, `wasm-pack` and
Python 3. A browser will not load WebAssembly from a `file:` address, so
the page has to come from the local server the command starts.

## What you are looking at

Each firefly is a managed actor with its own state, mailbox and timer. It
flashes when its timer runs out, tells its eight neighbours, and rests.
A rested firefly that hears a neighbour flashes shortly after. That rule
is all there is, and waves, rings and spirals come out of it.

| On the page | In the code |
|---|---|
| A light | One `Firefly` actor, named `firefly-N` after its cell |
| A flash reaching the next firefly | A `Flash` message sent to a neighbour's handle |
| The dark pause before the next flash | A timer armed with `send_after` |
| A swatted firefly coming back | Its colony restarts it from a blueprint |
| The three coloured bands | One-for-one, one-for-all and rest-for-one supervision |
| A slider changing every firefly | One broadcast through the broker |
| The label beside the pointer | The firefly's reply to an `ask` |

## Things to try

- Click one firefly in each band. A ring marks every actor that was
  stopped, and each ring closes when the supervisor has started a new
  actor in that cell.
- Hover before you click. The outlined fireflies are the ones that would
  restart together.
- Drag across a wave to cut it. The loose ends often curl into a spiral
  that then paces the whole meadow.
- Press **Swat every firefly**. The supervisors rebuild the meadow from
  nothing and the waves return on their own.
- Slow the fireflies down with the first two sliders, then shift-click
  one. A single ring spreads from the message you sent.

## How it is built

| File | Holds |
|---|---|
| `src/rhythm.rs` | When a firefly flashes, as functions of durations |
| `src/meadow.rs` | Which cells are neighbours and which colony owns them |
| `src/engine.rs` | The actors: fireflies, colonies and one keeper |
| `src/page.rs` | The calls the page makes, through `wasm-bindgen` |
| `web/` | The page. It paints what the actors report and decides nothing |

A restarted firefly is a new actor with a new handle. The keeper actor
knows which handle lives in each cell. It introduces every newcomer to
its neighbours and tells the neighbours about the newcomer.

The actors compile for any target. `tests/evening.rs` runs whole meadows
on a native runtime and checks what each supervision strategy restarts.

```shell
cargo nextest run --manifest-path demos/fireflies/Cargo.toml
```

## Limits

- A panic aborts a WebAssembly module, so a swat stops the firefly's actor
  instead of making it panic. Its supervisor restarts it either way.
- The page draws with WebGL and needs a browser that has it switched on.
- The typefaces in `web/fonts` are Besley and Instrument Sans, both under
  the SIL Open Font License. Their licenses sit beside them.
