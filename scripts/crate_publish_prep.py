#!/usr/bin/env python3
"""Verify that the library crates can be published as they are.

`cargo publish --dry-run` builds each crate as crates.io would have it. A
dependency on another of our crates comes from crates.io when its version is
there (also when yanked), even if this checkout has newer code under the same
version. So a crate that uses something its published dependency lacks fails on
its pull request, and not at the release.

Only a dependency whose version isn't on crates.io yet comes from this checkout:
cargo packages it along and builds the crate against that package. One pull
request can so raise a version and use what is new in it.

crates.io transport or HTTP failures fail the check. A timeout or 500 is not
treated as "unpublished".

Used by scripts/check_crate_publish_prep.sh and by
scripts/publish_workspace_crates.sh, which also asks here whether a version is
published and waits here until cargo can use a crate's dependencies.
"""

from __future__ import annotations

import argparse
import http.client
import json
import subprocess
import sys
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from email.utils import parsedate_to_datetime
from functools import cache, partial
from pathlib import Path
from typing import Callable, Sequence, TypeVar

ROOT = Path(__file__).resolve().parents[1]
INDEX_URL = "https://index.crates.io"
CRATES_IO_UA = "rho-crate-publish-prep/1.0 (https://github.com/matthewyjiang/rho)"
# How long a release waits for crates.io over one crate. crates.io lets its CDN
# keep an index file for 600 s (CACHE_CONTROL_INDEX in its src/storage.rs) and
# only logs a failed purge, so a new version can stay hidden that long. The
# minute on top is what cargo itself grants an upload to reach the index.
CRATES_IO_WAIT_SECONDS = 660
LONGEST_PAUSE_SECONDS = 30
PUBLISH_CRATES = (
    "rho-sdk",
    "rho-protocol",
    "rho-a2ui",
    "rho-browser",
    "rho-script",
    "rho-agent-tools",
    "rho-providers",
)
INTERNAL_PACKAGE_NAMES = frozenset(PUBLISH_CRATES)


@dataclass(frozen=True)
class WorkspacePackage:
    """One independently released workspace package."""

    name: str
    version: str
    manifest_path: Path


@dataclass(frozen=True)
class InternalDependency:
    """A path dependency on another released workspace package."""

    package_name: str
    version: str


class RegistryError(RuntimeError):
    """crates.io could not be queried reliably."""

    def __init__(self, message: str, *, retry_after: float = 0) -> None:
        super().__init__(message)
        self.retry_after = retry_after


VersionProbe = Callable[[str, str], bool]
Answer = TypeVar("Answer")


def run(*arguments: str, cwd: Path = ROOT) -> None:
    print(f"+ {' '.join(arguments)}", flush=True)
    subprocess.run(arguments, cwd=cwd, check=True)


def load_metadata(*, root: Path = ROOT) -> dict[str, object]:
    payload = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=root,
        text=True,
    )
    return json.loads(payload)


def load_workspace_packages(
    metadata: dict[str, object],
) -> dict[str, WorkspacePackage]:
    """Return released workspace packages keyed by package name."""
    packages: dict[str, WorkspacePackage] = {}
    for raw in metadata.get("packages", []):
        if not isinstance(raw, dict):
            continue
        name = raw.get("name")
        if name not in INTERNAL_PACKAGE_NAMES:
            continue
        version = raw.get("version")
        manifest = raw.get("manifest_path")
        if not isinstance(version, str) or not isinstance(manifest, str):
            raise RuntimeError(f"incomplete cargo metadata for {name!r}")
        manifest_path = Path(manifest)
        packages[name] = WorkspacePackage(
            name=name,
            version=version,
            manifest_path=manifest_path,
        )
    missing = INTERNAL_PACKAGE_NAMES.difference(packages)
    if missing:
        raise RuntimeError(
            "cargo metadata is missing released packages: "
            + ", ".join(sorted(missing))
        )
    return packages


def internal_dependencies_for(
    package_name: str,
    metadata: dict[str, object],
) -> tuple[InternalDependency, ...]:
    """Return internal path deps for package_name (normal and build only)."""
    packages = load_workspace_packages(metadata)
    target = None
    for raw in metadata.get("packages", []):
        if isinstance(raw, dict) and raw.get("name") == package_name:
            target = raw
            break
    if target is None:
        raise RuntimeError(f"package {package_name!r} not found in cargo metadata")

    deps: list[InternalDependency] = []
    seen: set[str] = set()
    for raw_dep in target.get("dependencies", []):
        if not isinstance(raw_dep, dict):
            continue
        kind = raw_dep.get("kind")
        if kind not in (None, "normal", "build"):
            continue
        dep_name = raw_dep.get("name")
        if dep_name not in INTERNAL_PACKAGE_NAMES:
            continue
        dep_path = raw_dep.get("path")
        if not isinstance(dep_path, str):
            continue
        if dep_name in seen:
            continue
        seen.add(dep_name)
        workspace_dep = packages[dep_name]
        deps.append(
            InternalDependency(
                package_name=dep_name,
                version=workspace_dep.version,
            )
        )
    deps.sort(key=lambda item: item.package_name)
    return tuple(deps)


def sparse_index_url(package_name: str) -> str:
    """Where crates.io's sparse index lists the versions of package_name."""
    name = package_name.lower()
    if len(name) < 4:
        raise ValueError(
            f"{package_name!r}: the index files names under 4 letters differently"
        )
    return f"{INDEX_URL}/{name[:2]}/{name[2:4]}/{name}"


def retry_after_seconds(value: str | None) -> float:
    """Seconds a Retry-After header asks for: a number or an HTTP date."""
    if value is None:
        return 0
    try:
        return max(0, int(value))
    except ValueError:
        pass
    try:
        return max(0, parsedate_to_datetime(value).timestamp() - time.time())
    except ValueError:
        return 0


def published_versions(
    package_name: str,
    *,
    opener: Callable[..., object] = urllib.request.urlopen,
    timeout_seconds: float = 20.0,
) -> dict[str, bool]:
    """Return each version crates.io's index lists, with whether it is yanked.

    This is the index cargo itself reads, so both see the same registry. Unlike
    the crates.io API, it is made of static files: the API answered a release
    check with HTTP 429 (run 51738599828).

    404 means the crate is absent. Any other HTTP status, a transport failure or
    an answer that is no index file raises RegistryError so callers fail closed.
    """
    url = sparse_index_url(package_name)
    request = urllib.request.Request(url, headers={"User-Agent": CRATES_IO_UA})
    try:
        with opener(request, timeout=timeout_seconds) as response:
            if response.status != 200:
                raise RegistryError(f"{url} returned HTTP {response.status}")
            body = response.read()
    except urllib.error.HTTPError as error:
        error.close()
        if error.code == 404:
            return {}
        raise RegistryError(
            f"{url} returned HTTP {error.code}: {error.reason}",
            retry_after=retry_after_seconds(error.headers.get("Retry-After")),
        ) from error
    except (OSError, http.client.HTTPException) as error:
        raise RegistryError(f"{url} request failed: {error!r}") from error

    try:
        # One JSON object per version. A crate in the index has at least one.
        lines = [json.loads(line) for line in body.splitlines()]
        versions = {line["vers"]: line["yanked"] for line in lines}
    except (ValueError, KeyError, TypeError) as error:
        raise RegistryError(f"{url} is no index file: {error!r}") from error
    if not versions:
        raise RegistryError(f"{url} is empty")
    return versions


def crates_io_version_available(package_name: str, version: str) -> bool:
    """Return True when crates.io's index lists the exact version.

    Yanked releases still count as present: publish verification should see the
    registry boundary rather than silently take the crate from the checkout.
    """
    return version in published_versions(package_name)


def ask_until_answered(question: Callable[[], Answer]) -> Answer:
    """Ask again after growing pauses while question raises RegistryError.

    Raises when CRATES_IO_WAIT_SECONDS are over, or at once when crates.io asks
    for a longer pause than is left.
    """
    deadline = time.monotonic() + CRATES_IO_WAIT_SECONDS
    next_pause = 1
    while True:
        try:
            return question()
        except RegistryError as error:
            left = deadline - time.monotonic()
            if left <= 0 or error.retry_after > left:
                asked = error.retry_after
                raise RegistryError(
                    f"{error}{f' (asks for {asked:.0f} s)' if asked else ''}. "
                    f"Gave up at the limit of {CRATES_IO_WAIT_SECONDS} s. Rerun the "
                    "release job later: it keeps what is already published and goes "
                    "on with the rest."
                ) from error
            pause = max(error.retry_after, min(next_pause, left))
            print(f"{error}; asking again in {pause:.0f} s", file=sys.stderr, flush=True)
        time.sleep(pause)
        next_pause = min(next_pause * 2, LONGEST_PAUSE_SECONDS)


def is_published(package_name: str, version: str) -> bool:
    """crates_io_version_available, asked again while there is no clear answer."""
    return ask_until_answered(
        lambda: crates_io_version_available(package_name, version)
    )


def check_usable(package_name: str, version: str) -> None:
    """Raise RegistryError while cargo can't build against this version."""
    crate = f"{package_name}@{version}"
    versions = published_versions(package_name)
    if version not in versions:
        raise RegistryError(
            f"{crate} is not in crates.io's index yet (if it was never uploaded, "
            "publish it first)"
        )
    if versions[version]:
        # It stays yanked, so waiting is no use. The dry run that follows shows
        # whether cargo can take a newer compatible version instead.
        print(f"{crate} is yanked, not waiting for it", flush=True)
        return
    command = ["cargo", "info", "--registry", "crates-io", crate]
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    if result.returncode != 0:
        raise RegistryError(f"cargo can't use {crate} yet: {result.stderr.strip()}")
    print(f"{crate} is ready for cargo", flush=True)


def unpublished_dependencies(
    package_name: str,
    *,
    metadata: dict[str, object],
    version_available: VersionProbe,
) -> tuple[str, ...]:
    """The internal dependencies whose workspace version isn't on crates.io."""
    return tuple(
        dep.package_name
        for dep in internal_dependencies_for(package_name, metadata)
        if not version_available(dep.package_name, dep.version)
    )


def verify_package(
    package_name: str,
    *,
    metadata: dict[str, object],
    version_available: VersionProbe,
    runner: Callable[..., None] = run,
) -> None:
    """Dry-run the publish of one package with its unpublished dependencies."""
    unpublished = unpublished_dependencies(
        package_name, metadata=metadata, version_available=version_available
    )
    if unpublished:
        names = ", ".join(unpublished)
        print(
            f"{package_name}: using local checkout for unpublished deps: {names}",
            flush=True,
        )
    packages = [flag for name in (package_name, *unpublished) for flag in ("-p", name)]
    runner("cargo", "publish", "--dry-run", "--locked", *packages)


def verify_all_packages() -> None:
    """Verify every independently released workspace crate."""
    metadata = load_metadata()
    version_available = cache(crates_io_version_available)
    for package_name in PUBLISH_CRATES:
        verify_package(
            package_name, metadata=metadata, version_available=version_available
        )
    print("Crate publish preparation checks passed", flush=True)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--unpublished-dependencies",
        metavar="PACKAGE",
        help="print PACKAGE's internal dependencies that are not on crates.io yet",
    )
    parser.add_argument(
        "--is-published",
        nargs=2,
        metavar=("PACKAGE", "VERSION"),
        help="print published or unpublished; fail when crates.io gives no answer",
    )
    parser.add_argument(
        "--wait-for-dependencies",
        metavar="PACKAGE",
        help="wait until cargo can use PACKAGE's internal dependencies",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    options = parser.parse_args(argv)

    if options.unpublished_dependencies:
        for name in unpublished_dependencies(
            options.unpublished_dependencies,
            metadata=load_metadata(),
            version_available=is_published,
        ):
            print(name)
        return 0

    if options.is_published:
        print("published" if is_published(*options.is_published) else "unpublished")
        return 0

    if options.wait_for_dependencies:
        package = options.wait_for_dependencies
        for dep in internal_dependencies_for(package, load_metadata()):
            ask_until_answered(
                partial(check_usable, dep.package_name, dep.version)
            )
        return 0

    verify_all_packages()
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except RegistryError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1) from error
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from error
