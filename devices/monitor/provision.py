"""Provision one opt-in NetworkManager Wi-Fi test over the board's USB UART."""

import argparse
import ipaddress
import os
import secrets
import subprocess
import time

import serial
from monitor_session import expect, gateway, monitor, provision, verify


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
                checks = monitor(port, host)
            finally:
                # Remove the RAM-only association even on an aborted test.
                reset(port)
    verify(args.readings, checks)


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
