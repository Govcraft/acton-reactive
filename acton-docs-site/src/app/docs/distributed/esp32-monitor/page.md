---
title: ESP32 Wi-Fi monitor
nextjs:
  metadata:
    title: ESP32 Wi-Fi monitor
    description: Run the same sensor, threshold and indicator actors on an ESP32 or an emulated ESP32-C6 and verify recovery after Wi-Fi loss.
---

The [monitor example](https://github.com/Govcraft/acton-reactive/tree/main/devices/monitor)
keeps the sensor and indicator on the ESP32. A single `ActorRef` lets the
sensor ask a local thermostat or an actor on the Linux gateway whether
the reading exceeds the limit. A second Acton process can set the limit.
Build the firmware and gateway from the same release. The sample uses route 254
for readings and separate routes for the thermostat.

## Run the firmware without USB

Install the Rust target, [espflash](https://github.com/esp-rs/espflash)
and [Espressif's esp-emu](https://github.com/espressif/esp-emulator).
The workspace CI uses espflash 4.7.0 and esp-emu 1.6.0 on Linux.
Run these commands from the repository root.

```shell
rustup target add riscv32imac-unknown-none-elf
make check-edge
make emulate-esp32c6
```

`check-edge` runs host tests, including a separate controller process.
`emulate-esp32c6` builds the release image, boots it in the C6 emulator
and provisions a virtual access point over UART0. The gateway listens on
loopback. No physical serial port or saved Wi-Fi profile is used.

A passing run reports unique readings, the number queued during the outage
and zero drops. The exact count depends on timing. To save the CSV after
the build, run `python3 -B devices/monitor/emulate.py --readings run.csv`
with an unused file name. The `execution` column shows which actor answered
each check. The gateway verifies online answers against the checks it ran.

## Follow one threshold change

1. The board starts at 30°C. A sensor actor generates a repeatable temperature
   sequence every 500 ms. The signal strength comes from the Wi-Fi driver.
2. Each reading travels to the gateway over an authenticated datagram.
   The storage actor writes and syncs the CSV before the gateway replies.
   The gateway deliberately discards the first reply. A retry produces
   one row for the reading.
3. The gateway sends a new threshold in a reply. The default is 28°C.
   A controller can select 27, 28 or 29°C instead. A later reading must
   report that threshold before the controller receives confirmation.
4. With the new limit, the sensor calls `monitor.threshold.v1` on
   `agent://lab.example/greenhouse/check_01h455vb4pex5vsknk084sn02q`.
   Discovery and the reply share a 250 ms budget. This check is pure,
   so the sensor can repeat it locally if the response is lost.
5. The board disconnects for three seconds. The local thermostat answers
   while the indicator continues. After DHCP completes, the board resolves
   the host again and resends queued readings in order under the new session.

The device retains up to 32 readings in RAM. When full, it keeps older
unacknowledged readings and counts lost samples. A reboot clears this queue.
The indicator reports `HOT` and `COOL` over UART. Enable the optional
`led-gpio2` feature only on a board with compatible wiring.

## Send the change from a second Acton process

Prepare two private identity directories using the [peer certificate layout](/docs/distributed/connecting-nodes).
In one terminal, start an emulated board with an authenticated control listener.

```shell
python3 -B devices/monitor/emulate.py --control 127.0.0.1:7400 ./gateway
```

In another terminal, replace `gateway.example` with the name in the gateway
certificate. Use the operator's own credentials.

```shell
cargo run --locked --manifest-path devices/monitor/Cargo.toml -p monitor-host -- set 127.0.0.1:7400 gateway.example ./operator 27
```

For a control connection across machines, bind and dial a reachable address.
The controller resolves `agent://lab.example/greenhouse/threshold_01h455vb4pex5vsknk084sn02q`
on the pinned gateway. `PENDING` means the gateway accepted the requested
value. `APPLIED` includes the first online reading that confirms the change
on disk. A repeated request for the same value observes the same result.
A conflicting change is rejected during the test.

## Use a physical board

The [hardware guide](https://github.com/Govcraft/acton-reactive/blob/main/devices/monitor/README.md)
covers building, wiring, flashing and explicit NetworkManager provisioning.
The original local thermostat ran on classic ESP32 hardware. The routed
firmware cross-compiles for the classic and passed the C6 emulator test. The C6 UART pin mapping and radio behavior on
a specific physical board still need a hardware run.

The [device link guide](/docs/distributed/device-links) covers both
directions of actor calls and how the datagram channel protects this example.
