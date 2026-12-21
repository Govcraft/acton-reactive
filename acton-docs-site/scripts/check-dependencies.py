#!/usr/bin/env python3
"""Check the dependency examples readers can actually copy from the site."""

import re
import tomllib
from html.parser import HTMLParser
from pathlib import Path


class CodeBlocks(HTMLParser):
    def __init__(self):
        super().__init__()
        self.blocks = []
        self.inside = False

    def handle_starttag(self, tag, attrs):
        if tag == "pre":
            self.inside = True
            self.blocks.append("")

    def handle_endtag(self, tag):
        if tag == "pre":
            self.inside = False

    def handle_data(self, data):
        if self.inside:
            self.blocks[-1] += data


def check(site):
    workspace = tomllib.loads((site.parent / "Cargo.toml").read_text())
    version = workspace["workspace"]["package"]["version"]
    app = site / "src/app"
    checked = 0
    for page in sorted(app.rglob("page.md")):
        source = page.read_text()
        if "{% $dep." not in source:
            continue
        relative = page.parent.relative_to(app)
        target = (site / "out" / relative).with_suffix(".html") if relative.parts else site / "out/index.html"
        rendered = CodeBlocks()
        rendered.feed(target.read_text())
        for block in re.findall(r"^```toml\n(.*?)^```", source, re.M | re.S):
            if "{% $dep." not in block:
                continue

            def dependency(match):
                feature = match[1]
                if feature == "base":
                    return f'acton-reactive = "{version}"'
                feature = re.sub(r"[A-Z]", lambda m: "-" + m[0].lower(), feature)
                return f'acton-reactive = {{ version = "{version}", features = ["{feature}"] }}'

            expected = re.sub(r"{%\s*\$dep\.(\w+)\s*%}", dependency, block)
            tomllib.loads(expected)
            if not any(text.strip() == expected.strip() for text in rendered.blocks):
                raise SystemExit(f"Missing or incomplete Cargo example in {target}\n{expected}")
            checked += 1
    if not checked:
        raise SystemExit("No dependency examples found")
    print(f"Verified {checked} rendered Cargo examples for Acton {version}")


if __name__ == "__main__":
    check(Path(__file__).resolve().parents[1])
