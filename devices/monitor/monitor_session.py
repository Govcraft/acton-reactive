"""Serial handshake, gateway process and reconnect checks for both boards."""

import csv
import re
import subprocess
import time
from contextlib import contextmanager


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
    return {
        tuple(map(int, match.groups()))
        for line in lines
        if (match := re.fullmatch(rb"CHECK (\d+) (\d+) (\d+) ([01])", line))
    }


def verify(path, checks):
    with open(path, encoding="ascii", newline="") as stream:
        rows = list(csv.DictReader(stream))
    if not rows:
        raise RuntimeError("No readings")
    if rows[0]["execution"] != "board":
        raise RuntimeError("The first decision must run on the board")
    first_session = rows[0]["session"]
    remote = []
    for i, row in enumerate(rows, 1):
        valid = (
            int(row["sequence"]) == i
            and int(row["alarm"]) == int(int(row["celsius"]) >= int(row["limit"]))
            and int(row["dropped"]) == 0
            and row["execution"] in {"board", "gateway"}
        )
        if not valid:
            raise RuntimeError("Invalid readings")
        if row["execution"] == "gateway":
            # Match the host handler's inputs and result to the persisted
            # reading. A selected route or a timed-out call is insufficient.
            decision = (i, int(row["celsius"]), int(row["limit"]), int(row["alarm"]))
            if row["rssi_dbm"] == "offline" or decision not in checks:
                raise RuntimeError("Missing or inconsistent host decision")
            remote.append(i)
    if not remote or rows[remote[0] - 1]["session"] != first_session:
        raise RuntimeError("No host decision before the radio pause")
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
    print(f"PASS host thermostat verified on readings {remote}, board active offline")
    print(
        f"PASS {len(rows)} unique readings, {len(queued)} queued during outage, zero drops"
    )
