"""Runs publish_workspace_crates.sh against a fake crates.io and a fake cargo."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import threading
import unittest
from email.utils import formatdate
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from scripts import crate_publish_prep as prep

ROOT = Path(__file__).resolve().parents[2]
ALL = ("--sdk", "--protocol", "--a2ui", "--browser", "--script", "--tools", "--providers")
ORDER = (
    "rho-sdk",
    "rho-protocol",
    "rho-a2ui",
    "rho-browser",
    "rho-script",
    "rho-agent-tools",
    "rho-providers",
)

# Stands in for cargo: the fake crates.io decides what it prints and returns.
FAKE_CARGO = """#!{python}
import json, sys, urllib.request
request = urllib.request.Request("{url}/cargo", json.dumps(sys.argv[1:]).encode())
answer = json.load(urllib.request.urlopen(request))
sys.stdout.write(answer["stdout"])
sys.stderr.write(answer["stderr"])
sys.exit(answer["code"])
"""

# Stands in for python3: the real crate_publish_prep.py, but it asks the fake
# crates.io, and a pause moves its clock instead of taking time.
FAKE_PYTHON = """#!{python}
import runpy, sys, time, urllib.request
if not sys.argv[1].endswith("crate_publish_prep.py"):
    import os
    os.execv("{python}", ["{python}", *sys.argv[1:]])
now = [0.0]
def sleep(seconds):
    now[0] += seconds
    real(urllib.request.Request("{url}/pause", str(seconds).encode())).close()
time.sleep = sleep
time.monotonic = lambda: now[0]
real = urllib.request.urlopen
def urlopen(request, timeout=None):
    prefix = "https://index.crates.io"
    assert request.full_url.startswith(prefix), request.full_url
    request.full_url = "{url}" + request.full_url[len(prefix):]
    return real(request)
urllib.request.urlopen = urlopen
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name="__main__")
"""


class FakeCratesIo:
    """A registry whose index can lag behind uploads and refuse to answer."""

    def __init__(self, metadata: dict[str, object]) -> None:
        self.metadata = metadata
        packages = prep.load_workspace_packages(metadata)
        self.versions = {name: packages[name].version for name in ORDER}
        self.published: set[str] = set()
        self.yanked: set[str] = set()
        # Questions about a crate the index still answers without its version.
        self.lag: dict[str, int] = {}
        # (status, Retry-After) answers to give before the real one.
        self.refusals: dict[str, list[tuple[int, str | None]]] = {}
        # Crates whose upload fails, with cargo's message.
        self.upload_errors: dict[str, str] = {}
        # Crates in the index that cargo can't download for this many tries.
        self.no_download: dict[str, int] = {}
        self.uploads: list[str] = []
        self.dry_runs: list[str] = []
        self.pauses: list[float] = []

    def index(self, name: str) -> tuple[int, str | None, str]:
        refusals = self.refusals.get(name)
        if refusals:
            status, retry_after = refusals.pop(0)
            return status, retry_after, ""
        lines = [{"vers": "0.0.1", "yanked": False}]
        if name in self.published:
            if self.lag.get(name, 0) > 0:
                self.lag[name] -= 1
            else:
                yanked = name in self.yanked
                lines.append({"vers": self.versions[name], "yanked": yanked})
        return 200, None, "\n".join(map(json.dumps, lines))

    def cargo(self, args: list[str]) -> dict[str, object]:
        def answer(code: int = 0, stdout: str = "", stderr: str = "") -> dict:
            return {"code": code, "stdout": stdout, "stderr": stderr}

        if args[0] == "metadata":
            return answer(stdout=json.dumps(self.metadata))
        if args[0] == "info":
            name = args[-1].split("@")[0]
            if name in self.yanked:
                return answer(101, stderr="error: could not find it\n")
            if self.no_download.get(name, 0) > 0:
                self.no_download[name] -= 1
                return answer(101, stderr="error: download failed\n")
            return answer()
        assert args[0] == "publish", args
        name = args[args.index("-p") + 1]
        if "--dry-run" in args:
            self.dry_runs.append(name)
            return answer()
        self.uploads.append(name)
        version = self.versions[name]
        if name in self.upload_errors:
            return answer(101, stderr=self.upload_errors[name])
        if name in self.published:
            return answer(101, stderr=already_uploaded(name, version))
        self.published.add(name)
        return answer()


def already_uploaded(name: str, version: str) -> str:
    """What cargo prints when crates.io refuses a version it already has."""
    return (
        f"error: failed to publish {name} v{version} to registry at "
        "https://crates.io\n\nCaused by:\n  the remote server responded with an "
        "error (status 400 Bad Request): crate version "
        f"`{version}` is already uploaded\n"
    )


def handler_for(registry: FakeCratesIo) -> type[BaseHTTPRequestHandler]:
    class Handler(BaseHTTPRequestHandler):
        def reply(self, status: int, body: str, retry_after: str | None = None) -> None:
            self.send_response(status)
            if retry_after is not None:
                self.send_header("Retry-After", retry_after)
            self.send_header("Content-Length", str(len(body.encode())))
            self.end_headers()
            self.wfile.write(body.encode())

        def do_GET(self) -> None:  # noqa: N802
            status, retry_after, body = registry.index(self.path.split("/")[-1])
            self.reply(status, body, retry_after)

        def do_POST(self) -> None:  # noqa: N802
            body = self.rfile.read(int(self.headers["Content-Length"])).decode()
            if self.path == "/pause":
                registry.pauses.append(float(body))
                self.reply(200, "")
            else:
                self.reply(200, json.dumps(registry.cargo(json.loads(body))))

        def log_message(self, *args: object) -> None:
            pass

    return Handler


class PublishScriptTests(unittest.TestCase):
    # Covers: a failed question read as "not published", and reruns that stop
    # Owner: release packaging scripts

    @classmethod
    def setUpClass(cls) -> None:
        cls.metadata = prep.load_metadata()

    def setUp(self) -> None:
        self.start_crates_io()

    def start_crates_io(self) -> None:
        """Start an empty registry, also for the next case of a table."""
        self.registry = FakeCratesIo(self.metadata)
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler_for(self.registry))
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.bin = Path(directory.name)
        url = f"http://127.0.0.1:{server.server_port}"
        for name, source in (("cargo", FAKE_CARGO), ("python3", FAKE_PYTHON)):
            path = self.bin / name
            path.write_text(source.replace("{python}", sys.executable).replace("{url}", url))
            path.chmod(0o755)

    def publish(self, *flags: str) -> int:
        """Run the script with only the fake cargo in reach."""
        sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True)
        script = ROOT / "scripts" / "publish_workspace_crates.sh"
        result = subprocess.run(
            ["bash", str(script), "--sha", sha.strip(), *flags],
            cwd=ROOT,
            env={
                "PATH": f"{self.bin}:/usr/bin:/bin",
                "HOME": str(self.bin),
                "CARGO_REGISTRY_TOKEN": "not-a-token",
            },
            capture_output=True,
            text=True,
        )
        self.output = result.stdout + result.stderr
        return result.returncode

    def test_a_rate_limit_is_asked_again_after_the_pause_it_names(self) -> None:
        for name, published, flag, refusals, uploads, pauses in (
            (
                "is it published?",
                set(),
                "--sdk",
                [(429, "7"), (429, None), (503, None)],
                ["rho-sdk"],
                [7, 2, 4],
            ),
            (
                "is the dependency ready?",
                {"rho-sdk", "rho-script"},
                "--providers",
                [(429, "40"), (500, None)],
                ["rho-providers"],
                [40, 2],
            ),
        ):
            with self.subTest(name):
                self.start_crates_io()
                self.registry.published = published
                self.registry.refusals = {"rho-sdk": refusals}
                self.assertEqual(self.publish(flag), 0, self.output)
                self.assertEqual(self.registry.uploads, uploads)
                self.assertEqual(self.registry.pauses, pauses)

    def test_no_answer_never_publishes(self) -> None:
        for name, refusals in (
            ("keeps refusing", [(429, None)] * 100),
            ("asks for more time than there is", [(429, "3600")]),
            ("asks for a far date", [(429, formatdate(4102444800, usegmt=True))]),
        ):
            with self.subTest(name):
                self.start_crates_io()
                self.registry.refusals = {"rho-sdk": refusals}
                self.assertNotEqual(self.publish(*ALL), 0)
                self.assertEqual(self.registry.uploads, [])
                self.assertEqual(self.registry.dry_runs, [])
                self.assertLessEqual(
                    sum(self.registry.pauses), prep.CRATES_IO_WAIT_SECONDS
                )

    def test_a_rerun_publishes_only_what_is_left(self) -> None:
        self.registry.upload_errors = {"rho-browser": "error: connection reset\n"}
        self.assertNotEqual(self.publish(*ALL), 0)
        self.assertEqual(self.registry.uploads, list(ORDER[:4]))

        self.registry.upload_errors = {}
        self.registry.uploads.clear()
        # The index doesn't show this one yet, so it is sent again and refused.
        self.registry.lag = {"rho-a2ui": 1}
        self.assertEqual(self.publish(*ALL), 0, self.output)
        self.assertEqual(self.registry.uploads, ["rho-a2ui", *ORDER[3:]])
        self.assertEqual(self.registry.published, set(ORDER))

    def test_only_a_refusal_of_this_very_version_counts_as_published(self) -> None:
        version = self.registry.versions["rho-sdk"]
        for name, error, goes_on in (
            ("upload refused", already_uploaded("rho-sdk", version), True),
            (
                "cargo's own check",
                f"error: crate rho-sdk@{version} already exists on crates.io index\n",
                True,
            ),
            ("another version", already_uploaded("rho-sdk", f"{version}0"), False),
            ("another crate", already_uploaded("rho-protocol", version), False),
            (
                "another cause",
                f"error: failed to publish rho-sdk v{version} to registry at "
                "https://crates.io\n\nCaused by:\n  status 403 Forbidden\n",
                False,
            ),
        ):
            with self.subTest(name):
                self.start_crates_io()
                self.registry.upload_errors = {"rho-sdk": error}
                code = self.publish("--sdk", "--a2ui")
                self.assertEqual(code == 0, goes_on, self.output)
                expected = ["rho-sdk", "rho-a2ui"] if goes_on else ["rho-sdk"]
                self.assertEqual(self.registry.uploads, expected)

    def test_a_crate_waits_until_cargo_can_use_what_it_needs(self) -> None:
        self.registry.published = {"rho-script"}
        self.registry.lag = {"rho-sdk": 3}
        self.registry.no_download = {"rho-sdk": 2}
        self.assertEqual(self.publish("--sdk", "--providers"), 0, self.output)
        self.assertEqual(self.registry.uploads, ["rho-sdk", "rho-providers"])
        self.assertEqual(self.registry.pauses, [1, 2, 4, 8, 16])

    def test_a_yanked_dependency_is_not_waited_for(self) -> None:
        self.registry.published = {"rho-sdk", "rho-script"}
        self.registry.yanked = {"rho-sdk"}
        self.assertEqual(self.publish("--providers"), 0, self.output)
        self.assertEqual(self.registry.dry_runs, ["rho-providers"])
        self.assertEqual(self.registry.pauses, [])

    def test_a_dependency_that_stays_hidden_stops_the_release(self) -> None:
        self.registry.lag = {"rho-sdk": 10_000}
        self.assertNotEqual(self.publish("--sdk", "--providers"), 0)
        self.assertEqual(self.registry.uploads, ["rho-sdk"])
        self.assertEqual(sum(self.registry.pauses), prep.CRATES_IO_WAIT_SECONDS)

    def test_a_dry_run_sends_nothing(self) -> None:
        self.registry.published = set(ORDER) - {"rho-providers"}
        self.assertEqual(self.publish(*ALL, "--dry-run"), 0, self.output)
        self.assertEqual(self.registry.dry_runs, ["rho-providers"])
        self.assertEqual(self.registry.uploads, [])


if __name__ == "__main__":
    unittest.main()
