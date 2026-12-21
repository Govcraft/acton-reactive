#!/usr/bin/env python3
"""Verify the skill embedded by Cargo and build a matching .skill archive."""

import io
import json
import re
import subprocess
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NAME = "acton-reactive"
SKILL = ROOT / "skills" / NAME


def read_skill(version):
    guide = (SKILL / "SKILL.md").read_text(encoding="utf-8")
    if f"\nname: {NAME}\n" not in guide or f"{NAME} {version}" not in guide:
        raise SystemExit(f"Check the skill name and version against {NAME} {version}")

    references = sorted((SKILL / "references").glob("*.md"))
    for reference in references:
        if f"references/{reference.name}" not in guide:
            raise SystemExit(f"Unlisted skill reference: {reference}")
    for path in re.findall(r"references/[\w-]+\.md", guide):
        if not (SKILL / path).is_file():
            raise SystemExit(f"Missing skill reference: {path}")

    cases = SKILL / "evals/evals.json"
    evaluations = json.loads(cases.read_text(encoding="utf-8"))
    if evaluations["skill_name"] != NAME or not evaluations["evals"]:
        raise SystemExit("Missing or mismatched skill evaluations")

    files = [SKILL / "SKILL.md", cases, *references]
    return {
        file.relative_to(SKILL.parent).as_posix(): file.read_bytes() for file in files
    }


def verify_crate(archive, files):
    prefix = f"{archive.stem}/skills/"
    remaining = files.copy()
    with tarfile.open(archive, "r:gz") as crate:
        for entry in crate:
            if not entry.name.startswith(prefix) or entry.isdir():
                continue
            name = entry.name.removeprefix(prefix)
            expected = remaining.pop(name, None)
            if not entry.isfile() or expected is None:
                raise SystemExit(f"Unexpected entry in {archive.name}: {entry.name}")
            if crate.extractfile(entry).read() != expected:
                raise SystemExit(f"Skill content differs in {archive.name}: {name}")
    if remaining:
        raise SystemExit(f"Missing from {archive.name}: {', '.join(remaining)}")


def bundle(files):
    # Stable order, permissions and timestamps keep local and CI output comparable.
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        for name, content in sorted(files.items()):
            entry = zipfile.ZipInfo(name)
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            archive.writestr(entry, content, compress_type=zipfile.ZIP_DEFLATED)
    with zipfile.ZipFile(data) as archive:
        if {name: archive.read(name) for name in archive.namelist()} != files:
            raise SystemExit("The standalone skill differs from the source")
    return data.getvalue()


def main():
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"],
            cwd=ROOT,
        )
    )
    version = next(p["version"] for p in metadata["packages"] if p["name"] == NAME)
    directory = Path(metadata["target_directory"]) / "package"
    package = directory / f"{NAME}-{version}.crate"
    files = read_skill(version)
    verify_crate(package, files)
    output = package.with_suffix(".skill")
    output.write_bytes(bundle(files))
    print(f"Verified {len(files)} skill files in {package.name} and {output}")


if __name__ == "__main__":
    main()
