#!/usr/bin/env python3
"""Build the demo pages and put them in the docs site.

Usage:
    scripts/build-demos.py [--no-compile] [regrowth] [starburst] [noctiluca]

Each demo is a page of its own in demos/<name>/web, with its actors compiled to
WebAssembly. This compiles them with wasm-pack and copies each page to
public/demos/<name>, which Next.js serves as /demos/<name>/index.html. The
copies are not checked in. Run this again after a change to a demo.

A demo page has a link to the docs that is hidden, because it leads nowhere
when `make regrowth`, `make starburst` or `make noctiluca` serves the page
alone. The copy shows it.
"""

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

SITE = Path(__file__).resolve().parent.parent
REPOSITORY = SITE.parent
DEMOS = ("regrowth", "starburst", "noctiluca")
HIDDEN = '<a class="docs" hidden '
SHOWN = '<a class="docs" '


def compile_actors(demo: Path) -> None:
    subprocess.run(
        ["wasm-pack", "build", str(demo), "--target", "web", "--release", "--no-pack",
         "--out-dir", "web/pkg", "--", "--locked"],
        check=True,
    )


def with_docs_link(page: str) -> str:
    """Return the page with its link to the docs in sight."""
    if page.count(HIDDEN) != 1:
        raise ValueError(f"expected one hidden link to the docs: {HIDDEN!r}")
    return page.replace(HIDDEN, SHOWN)


def publish(demo: Path, target: Path) -> None:
    page = with_docs_link((demo / "web" / "index.html").read_text(encoding="utf-8"))
    shutil.rmtree(target, ignore_errors=True)
    shutil.copytree(demo / "web", target, ignore=shutil.ignore_patterns("*.d.ts", ".gitignore"))
    (target / "index.html").write_text(page, encoding="utf-8")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("demos", nargs="*", metavar="demo", help=f"one of {', '.join(DEMOS)} (default: all)")
    ap.add_argument("--no-compile", action="store_true", help="copy the pages with the actors built last")
    args = ap.parse_args()
    unknown = sorted(set(args.demos) - set(DEMOS))
    if unknown:
        ap.error(f"no such demo: {', '.join(unknown)}")

    for name in args.demos or DEMOS:
        demo = REPOSITORY / "demos" / name
        # Compiling is slow, so find out first whether the page is fit.
        with_docs_link((demo / "web" / "index.html").read_text(encoding="utf-8"))
        if not args.no_compile:
            compile_actors(demo)
        if not any((demo / "web" / "pkg").glob("*.wasm")):
            print(f"error: {demo / 'web' / 'pkg'} holds no WebAssembly", file=sys.stderr)
            return 1
        publish(demo, SITE / "public" / "demos" / name)
        print(f"{name}: /demos/{name}/index.html")
    return 0


if __name__ == "__main__":
    sys.exit(main())
