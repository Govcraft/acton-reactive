"""Boot the release image on an emulated ESP32-C6 with a virtual WPA2 network."""

import argparse
import ipaddress
import json
import os
import secrets
import select
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from monitor_session import expect, gateway, monitor, provision, verify

HERE = Path(__file__).resolve().parent
# This network exists only inside esp-emu. Its gateway maps to host loopback.
VIRTUAL_WIFI = ("acton-emulated", "virtual-device")
HOST = ipaddress.IPv4Address("192.168.4.1")


def target(manifest):
    metadata = subprocess.check_output(
        [
            "cargo",
            "metadata",
            "--locked",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
            manifest,
        ]
    )
    return Path(json.loads(metadata)["target_directory"])


def merged_image(folder):
    elf = (
        target(HERE / "firmware/Cargo.toml")
        / "riscv32imac-unknown-none-elf/release/monitor-esp"
    )
    image = folder / "monitor.bin"
    subprocess.run(
        [
            "espflash",
            "save-image",
            "--chip",
            "esp32c6",
            "--flash-size",
            "4mb",
            "--merge",
            "--skip-padding",
            elf,
            image,
        ],
        stdout=sys.stderr,
        check=True,
    )
    return image


class Console:
    """Expose the emulator's UART0 pipes with a bounded serial-style read."""

    def __init__(self, child):
        self.child = child

    def write(self, data):
        self.child.stdin.write(data)

    def flush(self):
        self.child.stdin.flush()

    def read_until(self, end, size):
        line = bytearray()
        until = time.monotonic() + 0.25
        output = self.child.stdout
        while len(line) < size and not line.endswith(end):
            remaining = until - time.monotonic()
            if remaining <= 0 or not select.select([output], [], [], remaining)[0]:
                break
            byte = os.read(output.fileno(), 1)
            if not byte:
                raise RuntimeError("Emulator closed UART0")
            line.extend(byte)
        return bytes(line)


def run(args, image):
    ssid, password = VIRTUAL_WIFI
    command = [
        "esp-emu",
        "--chip",
        "esp32c6",
        "--firmware",
        image,
        "--net",
        "user,net=192.168.4.0/24",
        "--console",
        "uart0",
        "--wifi-auth",
        "wpa2-psk",
        "--wifi-ssid",
        ssid,
        "--wifi-password",
        password,
        "--timeout",
        "100s",
    ]
    key = secrets.token_bytes(32)
    with (
        gateway(args, "127.0.0.1", key) as (host, port),
        subprocess.Popen(
            command, stdin=subprocess.PIPE, stdout=subprocess.PIPE
        ) as child,
    ):
        try:
            uart = Console(child)
            expect(uart, b"ACTON READY 1")
            uart.write(b"ACTON11\n")
            uart.flush()
            expect(uart, b"ACTON CONFIG 1")
            provision(uart, (ssid.encode(), password.encode()), HOST, port, key)
            checks = monitor(uart, host)
        finally:
            child.terminate()
    verify(args.readings, checks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--readings", help="Save readings to a new CSV file")
    parser.add_argument(
        "--control",
        nargs=2,
        metavar=("BIND", "DIRECTORY"),
        help="Wait for a separate Acton controller to set the threshold",
    )
    args = parser.parse_args()
    args.gateway = target(HERE / "Cargo.toml") / "debug/monitor-host"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        args.readings = args.readings or folder / "readings.csv"
        run(args, merged_image(folder))


if __name__ == "__main__":
    main()
