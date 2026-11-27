#!/usr/bin/env python3
"""Synchronize LogMMO SemVer across VERSION, Cargo.toml, and Android Gradle.

Usage:
    uv run python scripts/bump_version.py 0.1.0-alpha.2
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SEMVER_RE = re.compile(
    r"^(?P<major>0|[1-9]\d*)\.(?P<minor>0|[1-9]\d*)\.(?P<patch>0|[1-9]\d*)"
    r"(?:-(?P<pre>[0-9A-Za-z.-]+))?$"
)


def compute_android_version_code(major: int, minor: int, patch: int, pre: str | None) -> int:
    """Derive a strictly monotonic Android versionCode from SemVer."""
    base = (major * 10000 + minor * 100 + patch) * 100
    if not pre:
        return base + 99
    m = re.search(r"(\d+)$", pre)
    pre_num = int(m.group(1)) if m else 1
    return base + min(pre_num, 98)


def main() -> int:
    if len(sys.argv) != 2:
        print("Usage: bump_version.py <semver>", file=sys.stderr)
        return 2

    version = sys.argv[1].lstrip("v").strip()
    match = SEMVER_RE.match(version)
    if not match:
        print(f"Error: invalid SemVer '{version}'", file=sys.stderr)
        return 1

    major = int(match.group("major"))
    minor = int(match.group("minor"))
    patch = int(match.group("patch"))
    pre = match.group("pre")
    version_code = compute_android_version_code(major, minor, patch, pre)

    (ROOT / "VERSION").write_text(version + "\n", encoding="utf-8")

    cargo_toml = ROOT / "Cargo.toml"
    cargo_text = cargo_toml.read_text(encoding="utf-8")
    cargo_new, count = re.subn(
        r'(\[workspace\.package\]\s+version\s*=\s*")[^"]+(")',
        rf"\g<1>{version}\g<2>",
        cargo_text,
        count=1,
    )
    if count != 1:
        print("Error: could not update [workspace.package] version in Cargo.toml", file=sys.stderr)
        return 1
    cargo_toml.write_text(cargo_new, encoding="utf-8")

    gradle = ROOT / "android" / "app" / "build.gradle.kts"
    gradle_text = gradle.read_text(encoding="utf-8")
    gradle_text = re.sub(
        r"(versionCode\s*=\s*)\d+",
        rf"\g<1>{version_code}",
        gradle_text,
        count=1,
    )
    gradle_text = re.sub(
        r'(versionName\s*=\s*")[^"]+(")',
        rf"\g<1>{version}\g<2>",
        gradle_text,
        count=1,
    )
    gradle.write_text(gradle_text, encoding="utf-8")

    print(f"Updated LogMMO version -> {version} (Android versionCode={version_code})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
