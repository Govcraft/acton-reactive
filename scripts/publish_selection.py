"""Validate a release dispatch and emit only allowlisted Cargo arguments."""

import json
import os
import re
import subprocess
from pathlib import Path


def selection(packages, ref, requested):
    versions = {p["name"]: p["version"] for p in packages}
    version = versions["acton-reactive"]
    expected = f"refs/tags/acton-reactive-v{version}"
    if ref != expected:
        raise SystemExit(f"Run Publish on {expected}")
    if set(versions.values()) != {version}:
        raise SystemExit("All Acton crates must share the release version")
    if requested == "workspace":
        return "--workspace"

    names = requested.split()
    if not names or len(names) != len(set(names)):
        raise SystemExit("Choose distinct crate names or workspace")
    for name in names:
        if name not in versions or not re.fullmatch(r"[a-zA-Z0-9_-]+", name):
            raise SystemExit("Choose only exact workspace crate names")
    return " ".join(f"--package={name}" for name in names)


def main():
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"]
        )
    )
    args = selection(
        metadata["packages"], os.environ["GITHUB_REF"], event["inputs"]["packages"]
    )
    print(f"selection={args}")


if __name__ == "__main__":
    main()
