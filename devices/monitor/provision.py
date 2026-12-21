"""Provision one opt-in NetworkManager Wi-Fi test over the board's USB UART."""

import argparse
import csv
import ipaddress
import os
import re
import secrets
import subprocess
import time
from contextlib import contextmanager

import serial


def profile(field, *tail, secret=False):
    command = ["nmcli", "--terse", "--escape", "no"]
    if secret:
        command.append("--show-secrets")
    return subprocess.check_output(
        [*command, "-g", field, *tail], stderr=subprocess.DEVNULL
    ).removesuffix(b"\n")


def connection(interface):
    uid = profile("GENERAL.CON-UUID", "device", "show", interface).decode("ascii")
    addr = profile("IP4.ADDRESS", "device", "show", interface).split(b"/")[0]
    return uid, ipaddress.IPv4Address(addr.decode("ascii"))


def settings(uid):
    query = ["connection", "show", "uuid", uid]
    ssid = profile("802-11-wireless.ssid", *query)
    for attempt in range(3):
        password = profile("802-11-wireless-security.psk", *query, secret=True)
        if password or attempt == 2:
            break
        time.sleep(1)
    if not (1 <= len(ssid) <= 32 and 8 <= len(password) <= 63):
        raise ValueError("WPA2 personal connection required")
    if b"\x00" in ssid + password:
        raise ValueError("Unsupported Wi-Fi settings")
    return ssid, password


def reset(port):
    port.dtr = False
    port.rts = True
    time.sleep(0.15)
    port.reset_input_buffer()
    port.rts = False


def expect(port, token):
    until = time.monotonic() + 6
    while time.monotonic() < until:
        if port.read_until(b"\n", size=256).strip() == token:
            return
    raise RuntimeError("Board handshake failed")


@contextmanager
def gateway(args, address, key):
    command = [args.gateway, str(address), args.readings]
    if args.control:
        command.extend(["--control", *args.control])
    with subprocess.Popen(
        command,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    ) as host:
        try:
            host.stdin.write(key)
            host.stdin.close()
            match = re.fullmatch(
                rb"READY ([0-9]{1,5})(?: ([0-9a-f.:\[\]]+))?\n", host.stdout.readline()
            )
            if not match or bool(args.control) != bool(match[2]):
                raise RuntimeError("Gateway startup failed")
            if args.control:
                print(f"CONTROL {match[2].decode('ascii')}", flush=True)
            yield host, int(match[1])
        finally:
            if host.poll() is None:
                host.terminate()


def provision(port, wifi, address, udp, key):
    # The firmware never echoes the payload. Never forward arbitrary UART
    # data, command output, config fields or the channel key to a console.
    ssid, password = wifi
    header = bytes([len(ssid), len(password)]) + address.packed + udp.to_bytes(2, "big")
    for block in (header, key, ssid, password):
        port.write(block)
        port.flush()
        time.sleep(0.015)
    expect(port, b"ACTON START")


def monitor(port, host):
    statuses = {
        b"ASSOCIATED",
        b"DHCP",
        b"OFFLINE",
        b"PAUSE",
        b"HOT",
        b"COOL",
        b"RADIO ERROR",
    }
    end = time.monotonic() + 95
    while host.poll() is None and time.monotonic() < end:
        line = port.read_until(b"\n", size=128).strip()
        if line.startswith(b"ACTON ") and line[6:] in statuses:
            print(line.decode("ascii"), flush=True)
        if line == b"ACTON RADIO ERROR" or line == b"ACTON READY 1":
            raise RuntimeError("Board reset or failed to start")
    if host.poll() != 0:
        raise RuntimeError("Gateway could not verify recovery")
    lines = host.stdout.read().splitlines()
    if not any(line.startswith(b"PASS ") for line in lines):
        raise RuntimeError("Missing completion receipt")


def verify(path):
    with open(path, encoding="ascii", newline="") as stream:
        rows = list(csv.DictReader(stream))
    if not rows:
        raise RuntimeError("No readings")
    for i, row in enumerate(rows, 1):
        valid = (
            int(row["sequence"]) == i
            and int(row["alarm"]) == int(int(row["celsius"]) >= int(row["limit"]))
            and int(row["dropped"]) == 0
        )
        if not valid:
            raise RuntimeError("Invalid readings")
    final = int(rows[-1]["session"])
    queued = [
        row
        for row in rows
        if int(row["session"]) == final and row["rssi_dbm"] == "offline"
    ]
    if (
        final <= int(rows[0]["session"])
        or rows[-1]["rssi_dbm"] == "offline"
        or len(queued) < 4
        or {row["alarm"] for row in queued} != {"0", "1"}
    ):
        raise RuntimeError("Incomplete reconnect test")
    print(
        f"PASS {len(rows)} unique readings, {len(queued)} queued during outage, zero drops"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", required=True)
    parser.add_argument("--interface", required=True)
    parser.add_argument("--gateway", required=True)
    parser.add_argument("--readings", required=True)
    parser.add_argument(
        "--control",
        nargs=2,
        metavar=("BIND", "DIRECTORY"),
        help="Wait for an authenticated Acton controller to set the threshold",
    )
    args = parser.parse_args()
    os.umask(0o077)
    uid, address = connection(args.interface)
    with serial.Serial(
        args.port, 115200, timeout=0.25, write_timeout=2, exclusive=True
    ) as port:
        reset(port)
        expect(port, b"ACTON READY 1")
        port.write(b"ACTON11\n")
        expect(port, b"ACTON CONFIG 1")
        wifi = settings(uid)
        key = secrets.token_bytes(32)
        with gateway(args, address, key) as (host, udp):
            if connection(args.interface) != (uid, address):
                raise RuntimeError("Connection changed")
            try:
                provision(port, wifi, address, udp, key)
                del key, wifi
                monitor(port, host)
            finally:
                # Remove the RAM-only association even on an aborted test.
                reset(port)
    verify(args.readings)


if __name__ == "__main__":
    try:
        main()
    except (
        ValueError,
        OSError,
        serial.SerialException,
        subprocess.SubprocessError,
    ) as problem:
        raise SystemExit(
            f"Local provisioning failed ({type(problem).__name__})"
        ) from None
