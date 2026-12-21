# Control a Wi-Fi monitor from an Acton actor

The sensor, threshold and indicator run in [acton-monitor](src/actors.rs)
on a fixed-capacity Acton scheduler. The board and host tests use the same
handlers. The [Linux gateway](gateway/src/main.rs) persists readings, drives
the dashboard and deliberately loses one acknowledgement before asking
the board to disconnect. Commands below run from the repository root.

## Boot the firmware in an emulator

Install stable Rust with Clippy, cargo-nextest, Python 3.11 or newer,
[espflash](https://github.com/esp-rs/espflash) and
[Espressif's esp-emu](https://github.com/espressif/esp-emulator).
CI pins espflash 4.7.0 and esp-emu 1.6.0. Put both programs on `PATH`.

```sh
rustup target add riscv32imac-unknown-none-elf
make check-edge
make emulate-esp32c6
```

`check-edge` runs the host-side tests. `check-esp32c6` cross-compiles and
lints the firmware. `emulate-esp32c6` builds the gateway, creates a merged
flash image and runs the firmware against an emulated WPA2 access point.
This path uses a virtual UART and a loopback gateway. It never opens a
physical device or queries NetworkManager.

To keep the measurements after the first build, run
`python3 -B devices/monitor/emulate.py --readings readings.csv`. Choose a
fresh file on each run. With a custom `CARGO_TARGET_DIR`, set the same
variable when running the script and building the binaries.

## Control the threshold from another process

Prepare [one private identity directory per node](../../acton-docs-site/src/app/docs/distributed/connecting-nodes/page.md).
Each contains `ca.der`, `cert.der`, `key.der` and the intended peer's
public certificate as `peer.der`. The gateway and operator use different
keys and certificates. The example expects leaves signed directly by the
root and suitable for both client and server use.

After the build, run the gateway and board in one terminal.

```sh
python3 -B devices/monitor/emulate.py --control 127.0.0.1:7400 ./gateway
```

Once the first terminal prints `CONTROL`, run the operator in a second
terminal. Replace `gateway.example` with the name on the gateway certificate.

```sh
cargo run --locked --manifest-path devices/monitor/Cargo.toml -p monitor-host -- \
  set 127.0.0.1:7400 gateway.example ./operator 27
```

Use a routable TCP address on the gateway for a second computer.
The operator asks the pinned gateway for
`agent://lab.example/greenhouse/threshold_01h455vb4pex5vsknk084sn02q`.
The gateway records one target per session. A repeated command observes
the same change. A second, conflicting target is rejected. Choose 27, 28
or 29°C so the sequence exercises both alarm states during the outage.

The board first reports 30°C as the threshold. The gateway sends the new
limit in its reply to an authenticated reading. `PENDING` means the gateway
has accepted the command. `APPLIED` identifies a later online reading that
reported the new limit and was synced to disk. Without `--control`, the
gateway requests 28°C locally.

## Run the same test on a board

Use a development board with a compatible 4 MiB flash layout, UART0 and
automatic reset through the USB-to-UART bridge. The classic ESP32 has
passed on hardware. The ESP32-C6 image has passed in emulation.

| Board | Rust target | UART0 RX / TX |
| --- | --- | --- |
| Classic ESP32 | `xtensa-esp32-none-elf` | GPIO3 / GPIO1 |
| ESP32-C6 | `riscv32imac-unknown-none-elf` | GPIO17 / GPIO16 |

Use the UART bridge on a C6 board with multiple USB connectors. The
firmware reads UART0. A board exposing only the native USB Serial/JTAG
console needs a suitable UART connection. The indicator prints `HOT` and
`COOL` on UART0. Enable `led-gpio2` only when GPIO2 is wired to a suitable
active-high LED.

Install Python with pyserial and check that the board and gateway can
reach one another over IPv4. The script uses the active NetworkManager
profile on the named interface. It needs a 2.4 GHz WPA2 Personal network
and permission to read the passphrase. The board needs DHCP and access
to the gateway's ephemeral UDP port.

Build the gateway and the firmware for your chip. The examples below use
Cargo's default target directories.

```sh
cargo build --manifest-path devices/monitor/Cargo.toml -p monitor-host --locked
make check-esp32c6
```

For a classic ESP32, install an [Xtensa toolchain](https://github.com/esp-rs/espup)
and load its environment. Build with the following command.

```sh
RUSTFLAGS="-C link-arg=-Tlinkall.x" cargo +esp build -Z build-std=core,alloc \
  --manifest-path devices/monitor/firmware/Cargo.toml --release --locked \
  --target xtensa-esp32-none-elf
```

**Flashing replaces the existing firmware and partition table.** Identify
the correct port and board, preserve any data you need and check the flash
layout and protection settings first. This example assumes a development
board without secure boot or flash encryption. Select one chip and matching
target. For a C6 set `CHIP=esp32c6` and `TARGET=riscv32imac-unknown-none-elf`.

```sh
PORT=/dev/ttyUSB0
CHIP=esp32
TARGET=xtensa-esp32-none-elf
espflash flash --port "$PORT" --chip "$CHIP" --flash-size 4mb \
  "devices/monitor/firmware/target/$TARGET/release/monitor-esp"
```

Run only on a trusted board, USB link and gateway. Replace `wlan0` with
the network interface you explicitly want to share with the board.

```sh
python3 -B devices/monitor/provision.py --port "$PORT" --interface wlan0 \
  --gateway devices/monitor/target/debug/monitor-host --readings board.csv
```

Append `--control 127.0.0.1:7400 ./gateway` to use the remote operator
shown above. The script waits for the Acton handshake, provisions the
network and a fresh session key through the UART and resets the board on
exit. The firmware keeps the configuration in memory. Resetting the board
ends the session and leaves the monitor firmware installed.

## Read the result

A passing run prints a count of unique readings and the number queued
offline. The exact count depends on radio timing.

- Temperature comes from a repeatable sequence. RSSI comes from the radio
  driver. The threshold actor makes one decision every 500 ms.
- The board queues 32 readings in RAM. When full it preserves earlier
  readings and counts drops. The check fails on any gap or loss.
- Each retry uses a fresh authenticated packet with the original reading
  sequence. The gateway acknowledges only after syncing the CSV and
  does not append a second row for a duplicate.
- During a three-second radio pause, the board continues evaluating the
  threshold. The test requires both alarm states offline, at least four
  buffered readings and an online reading from a later session.
- A power cycle loses unacknowledged samples. The CSV and command are
  scoped to one test session. Use [durable actors](../../acton-docs-site/src/app/docs/distributed/durable-actors/page.md)
  on a host when updates must survive process or node loss.
