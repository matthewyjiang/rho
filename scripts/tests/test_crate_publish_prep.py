from __future__ import annotations

import io
import unittest
from email.message import Message
from pathlib import Path

from scripts import crate_publish_prep as prep


ROOT = Path(__file__).resolve().parents[2]


class CratesIoProbeTests(unittest.TestCase):
    # Covers: only an answer that lacks the crate or version means unpublished
    # Owner: release packaging scripts

    INDEX = (
        b'{"name":"rho-sdk","vers":"1.0.0","yanked":true}\n'
        b'{"name":"rho-sdk","vers":"1.1.0","yanked":false}\n'
    )

    def available(self, version: str, answer: bytes | Exception) -> bool:
        """What the probe says when the index answers `answer`."""

        def opener(request, timeout=0):  # noqa: ANN001, ANN202
            self.assertEqual(
                request.full_url, "https://index.crates.io/rh/o-/rho-sdk"
            )
            if isinstance(answer, Exception):
                raise answer
            response = io.BytesIO(answer)
            response.status = 200
            return response

        return version in prep.published_versions("rho-sdk", opener=opener)

    @staticmethod
    def http_error(code: int) -> prep.urllib.error.HTTPError:
        return prep.urllib.error.HTTPError(
            url="", code=code, msg="", hdrs=Message(), fp=io.BytesIO()
        )

    def test_reads_what_the_index_lists(self) -> None:
        for name, version, answer, expected in (
            ("listed", "1.1.0", self.INDEX, True),
            ("yanked", "1.0.0", self.INDEX, True),
            ("missing version", "1.1", self.INDEX, False),
            ("missing crate", "1.0.0", self.http_error(404), False),
        ):
            with self.subTest(name):
                self.assertIs(self.available(version, answer), expected)

    def test_fails_closed_on_any_other_answer(self) -> None:
        for name, answer in (
            ("rate limit", self.http_error(429)),
            ("server error", self.http_error(500)),
            ("offline", prep.urllib.error.URLError("offline")),
            ("timeout", TimeoutError()),
            ("cut off", prep.http.client.IncompleteRead(b"")),
            ("cut-off line", self.INDEX + b'{"name":"rho-sdk","ve'),
            ("line without a version", self.INDEX + b'{"name":"rho-sdk"}'),
            ("line that is no object", self.INDEX + b"[]"),
            ("no JSON", b"<html></html>"),
            ("empty", b""),
        ):
            # Also for a version that a readable line lists.
            for version in ("1.0.0", "9.9.9"):
                with self.subTest(name, version=version):
                    with self.assertRaises(prep.RegistryError):
                        self.available(version, answer)

    def test_refuses_names_the_index_files_differently(self) -> None:
        with self.assertRaises(ValueError):
            prep.sparse_index_url("rho")


class WorkspaceGraphTests(unittest.TestCase):
    def test_providers_depends_on_script_and_sdk(self) -> None:
        metadata = prep.load_metadata(root=ROOT)
        deps = prep.internal_dependencies_for("rho-providers", metadata)
        self.assertEqual([dep.package_name for dep in deps], ["rho-script", "rho-sdk"])


class VerifyCommandTests(unittest.TestCase):
    # Covers: one unpublished dependency must not bring in the checkout's code of
    # a published one, which hides that a crate needs more than crates.io has
    # Owner: release packaging scripts

    def test_only_unpublished_dependencies_come_from_the_checkout(self) -> None:
        metadata = prep.load_metadata()
        for unpublished in ([], ["rho-script"], ["rho-script", "rho-sdk"]):
            with self.subTest(unpublished=unpublished):
                commands: list[tuple[str, ...]] = []
                prep.verify_package(
                    "rho-providers",
                    metadata=metadata,
                    version_available=lambda name, _version: name not in unpublished,
                    runner=lambda *arguments: commands.append(arguments),
                )
                packages = [
                    flag
                    for name in ["rho-providers", *unpublished]
                    for flag in ("-p", name)
                ]
                self.assertEqual(
                    commands, [("cargo", "publish", "--dry-run", "--locked", *packages)]
                )


if __name__ == "__main__":
    unittest.main()
