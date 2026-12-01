#!/usr/bin/env python3
"""Pin a chrome-headless-shell build for rho-browser to download.

Chrome for Testing publishes no checksums, so this downloads each platform's
archive once, records its sha256 and size, checks that it holds what
rho-browser unpacks (regular files only, with the executable where rho looks
for it), and rewrites the pin block in crates/rho-browser/src/install/pin.rs.
Each archive is held in a temporary file only while it is checked.

    python3 scripts/pin_chrome_headless_shell.py 158.0.8127.88
    python3 scripts/pin_chrome_headless_shell.py --latest-stable
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import stat
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PIN_FILE = ROOT / "crates" / "rho-browser" / "src" / "install" / "pin.rs"
DOWNLOADS = "https://storage.googleapis.com/chrome-for-testing-public"
LAST_KNOWN_GOOD = (
    "https://googlechromelabs.github.io/chrome-for-testing/"
    "last-known-good-versions.json"
)
# rho's Platform variant for each Chrome for Testing platform it pins.
PLATFORMS = {
    "linux64": "Linux64",
    "linux-arm64": "LinuxArm64",
    "mac-arm64": "MacArm64",
    "mac-x64": "MacX64",
    "win64": "Win64",
}
BEGIN = "// BEGIN pin: written by scripts/pin_chrome_headless_shell.py"
END = "// END pin"
VERSION_PATTERN = re.compile(r"^\d+\.\d+\.\d+\.\d+$")


def archive_url(version: str, platform: str) -> str:
    return f"{DOWNLOADS}/{version}/{platform}/chrome-headless-shell-{platform}.zip"


def latest_stable() -> str:
    with urllib.request.urlopen(LAST_KNOWN_GOOD, timeout=60) as response:
        return json.load(response)["channels"]["Stable"]["version"]


def executable(platform: str) -> str:
    name = "chrome-headless-shell.exe" if platform.startswith("win") else "chrome-headless-shell"
    return f"chrome-headless-shell-{platform}/{name}"


def escapes(name: str) -> bool:
    """Whether an entry named `name` could land outside the build. rho-browser
    refuses an entry with more `..` than directories before it (the zip
    crate's `enclosed_name`); this also refuses absolute paths, Windows drives
    and NULs, which no Chrome for Testing archive has."""
    if "\0" in name:
        return True
    path = name.replace("\\", "/")
    if path.startswith("/") or re.match(r"[A-Za-z]:", path):
        return True
    depth = 0
    for part in path.split("/"):
        if part == "..":
            depth -= 1
            if depth < 0:
                return True
        elif part not in ("", "."):
            depth += 1
    return False


def check_contents(archive: zipfile.ZipFile, platform: str) -> None:
    """Fail unless rho-browser can unpack `archive` and find its executable."""
    for entry in archive.infolist():
        if escapes(entry.filename):
            raise SystemExit(f"{platform}: {entry.filename} leaves the archive, which rho-browser refuses")
        if stat.S_ISLNK(entry.external_attr >> 16):
            raise SystemExit(f"{platform}: {entry.filename} is a symlink, which rho-browser refuses")
    if executable(platform) not in archive.namelist():
        raise SystemExit(f"{platform}: no {executable(platform)} in the archive")


def measure(url: str, platform: str) -> tuple[str, int]:
    """Download `url`, check its contents, and return its sha256 and size."""
    digest = hashlib.sha256()
    size = 0
    with tempfile.TemporaryFile() as spool:
        with urllib.request.urlopen(url, timeout=60) as response:
            while chunk := response.read(1 << 20):
                digest.update(chunk)
                spool.write(chunk)
                size += len(chunk)
        with zipfile.ZipFile(spool) as archive:
            check_contents(archive, platform)
    return digest.hexdigest(), size


def render(version: str, archives: dict[str, tuple[str, int]]) -> str:
    lines = [
        BEGIN,
        f'pub const VERSION: &str = "{version}";',
        "",
        "pub(super) fn archive(platform: Platform) -> PinnedArchive {",
        "    match platform {",
    ]
    for platform, (sha256, size) in archives.items():
        lines += [
            f"        Platform::{PLATFORMS[platform]} => PinnedArchive {{",
            f'            sha256: "{sha256}",',
            f"            size: {size:_},",
            "        },",
        ]
    lines += ["    }", "}", END]
    return "\n".join(lines)


def rewrite(source: str, block: str) -> str:
    start = source.index(BEGIN)
    end = source.index(END, start) + len(END)
    return source[:start] + block + source[end:]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    which = parser.add_mutually_exclusive_group(required=True)
    which.add_argument("version", nargs="?", help="a Chrome for Testing version")
    which.add_argument("--latest-stable", action="store_true")
    args = parser.parse_args(argv)
    version = latest_stable() if args.latest_stable else args.version
    if not VERSION_PATTERN.match(version):
        parser.error(f"not a Chrome version: {version!r}")
    archives = {}
    for platform in PLATFORMS:
        url = archive_url(version, platform)
        print(f"measuring {url}", file=sys.stderr)
        archives[platform] = measure(url, platform)
    PIN_FILE.write_text(rewrite(PIN_FILE.read_text(), render(version, archives)))
    print(f"pinned chrome-headless-shell {version} in {PIN_FILE.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
