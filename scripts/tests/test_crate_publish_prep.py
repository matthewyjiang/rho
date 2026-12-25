from __future__ import annotations

import io
import unittest
from email.message import Message
from pathlib import Path

from scripts import crate_publish_prep as prep



ROOT = Path(__file__).resolve().parents[2]


def _dep(
    name: str, version: str, path: str = "crates/example"
) -> prep.InternalDependency:
    return prep.InternalDependency(
        package_name=name,
        version=version,
        package_root=ROOT / path,
    )


class PathPatchPolicyTests(unittest.TestCase):
    # Covers: published internal dep versions must verify against crates.io
    # Owner: release packaging scripts

    def test_omits_patch_when_exact_version_is_on_crates_io(self) -> None:
        deps = (_dep("rho-sdk", "1.17.1", "crates/rho-sdk"),)
        patches = prep.path_patches_for_dependencies(
            deps, version_available=lambda name, version: True
        )
        self.assertEqual(patches, ())

    def test_keeps_patch_when_version_is_unpublished(self) -> None:
        deps = (
            _dep("rho-sdk", "1.18.0", "crates/rho-sdk"),
            _dep("rho-providers", "0.18.0", "crates/rho-providers"),
        )
        available = {("rho-sdk", "1.18.0"): False, ("rho-providers", "0.18.0"): True}
        patches = prep.path_patches_for_dependencies(
            deps,
            version_available=lambda name, version: available[(name, version)],
        )
        self.assertEqual(
            patches,
            (
                prep.PathPatch(
                    package_name="rho-sdk",
                    path=ROOT / "crates" / "rho-sdk",
                ),
            ),
        )

    def test_caches_registry_lookups_across_packages(self) -> None:
        calls: list[tuple[str, str]] = []

        def probe(name: str, version: str) -> bool:
            calls.append((name, version))
            return False

        cache: dict[tuple[str, str], bool] = {}
        deps = (_dep("rho-sdk", "1.18.0", "crates/rho-sdk"),)
        first = prep.path_patches_for_dependencies(
            deps, version_available=probe, cache=cache
        )
        second = prep.path_patches_for_dependencies(
            deps, version_available=probe, cache=cache
        )
        self.assertEqual(first, second)
        self.assertEqual(calls, [("rho-sdk", "1.18.0")])

    def test_select_patches_full_internal_closure_when_any_unpublished(self) -> None:
        # Covers: path-patch only the unpublished leaf would dual-load rho-sdk
        # Owner: release packaging scripts
        metadata = prep.load_metadata()
        packages = prep.load_workspace_packages(metadata)
        available = {
            (name, packages[name].version): name != "rho-agent-tools"
            for name in prep.INTERNAL_PACKAGE_NAMES
        }
        patches = prep.select_path_patches(
            "rho-coding-agent",
            metadata=metadata,
            version_available=lambda name, version: available[(name, version)],
        )
        patched = {patch.package_name for patch in patches}
        self.assertEqual(
            patched,
            {
                "rho-sdk",
                "rho-protocol",
                "rho-providers",
                "rho-agent-tools",
                "rho-a2ui",
                "rho-browser",
            },
        )

    def test_select_patches_empty_when_all_direct_deps_published(self) -> None:
        metadata = prep.load_metadata()
        patches = prep.select_path_patches(
            "rho-coding-agent",
            metadata=metadata,
            version_available=lambda _name, _version: True,
        )
        self.assertEqual(patches, ())


class CargoConfigFlagTests(unittest.TestCase):
    def test_uses_package_name_and_relative_path(self) -> None:
        patch = prep.PathPatch(
            package_name="rho-agent-tools",
            path=ROOT / "crates" / "rho-tools",
        )
        self.assertEqual(
            patch.cargo_config_flag(relative_to=ROOT),
            'patch.crates-io.rho-agent-tools.path="crates/rho-tools"',
        )
        self.assertEqual(
            prep.cargo_config_flags((patch,), relative_to=ROOT),
            (
                "--config",
                'patch.crates-io.rho-agent-tools.path="crates/rho-tools"',
            ),
        )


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
    def test_resolves_renamed_tools_dependency_to_package_name(self) -> None:
        metadata = prep.load_metadata(root=ROOT)
        deps = prep.internal_dependencies_for("rho-coding-agent", metadata)
        names = {dep.package_name for dep in deps}
        self.assertIn("rho-agent-tools", names)
        self.assertIn("rho-providers", names)
        self.assertIn("rho-sdk", names)
        tools = next(dep for dep in deps if dep.package_name == "rho-agent-tools")
        self.assertTrue(str(tools.package_root).endswith("crates/rho-tools"))

    def test_providers_only_depends_on_sdk(self) -> None:
        metadata = prep.load_metadata(root=ROOT)
        deps = prep.internal_dependencies_for("rho-providers", metadata)
        self.assertEqual([dep.package_name for dep in deps], ["rho-sdk"])


class VerifyCommandTests(unittest.TestCase):
    def test_verify_package_uses_selective_flags(self) -> None:
        commands: list[tuple[str, ...]] = []

        def runner(*arguments: str, cwd=None) -> None:  # noqa: ANN001
            commands.append(arguments)

        metadata = {
            "packages": [
                {
                    "name": "rho-sdk",
                    "version": "1.17.1",
                    "manifest_path": str(ROOT / "crates" / "rho-sdk" / "Cargo.toml"),
                    "dependencies": [],
                },
                {
                    "name": "rho-agent-tools",
                    "version": "0.12.5",
                    "manifest_path": str(ROOT / "crates" / "rho-tools" / "Cargo.toml"),
                    "dependencies": [],
                },
                {
                    "name": "rho-providers",
                    "version": "0.18.0",
                    "manifest_path": str(
                        ROOT / "crates" / "rho-providers" / "Cargo.toml"
                    ),
                    "dependencies": [
                        {
                            "name": "rho-sdk",
                            "path": str(ROOT / "crates" / "rho-sdk"),
                            "kind": None,
                        }
                    ],
                },
                {
                    "name": "rho-protocol",
                    "version": "1.0.0",
                    "manifest_path": str(
                        ROOT / "crates" / "rho-protocol" / "Cargo.toml"
                    ),
                    "dependencies": [],
                },
                {
                    "name": "rho-a2ui",
                    "version": "0.1.0",
                    "manifest_path": str(ROOT / "crates" / "rho-a2ui" / "Cargo.toml"),
                    "dependencies": [],
                },
                {
                    "name": "rho-browser",
                    "version": "0.1.0",
                    "manifest_path": str(ROOT / "crates" / "rho-browser" / "Cargo.toml"),
                    "dependencies": [],
                },
                {
                    "name": "rho-coding-agent",
                    "version": "1.32.0",
                    "manifest_path": str(ROOT / "crates" / "rho" / "Cargo.toml"),
                    "dependencies": [],
                },
            ]
        }

        prep.verify_package(
            "rho-providers",
            metadata=metadata,
            root=ROOT,
            version_available=lambda name, version: True,
            runner=runner,
        )
        self.assertEqual(
            commands,
            [
                (
                    "cargo",
                    "publish",
                    "--dry-run",
                    "--locked",
                    "-p",
                    "rho-providers",
                )
            ],
        )

        commands.clear()
        prep.verify_package(
            "rho-providers",
            metadata=metadata,
            root=ROOT,
            version_available=lambda name, version: False,
            runner=runner,
        )
        self.assertEqual(
            commands[0][:6],
            (
                "cargo",
                "publish",
                "--dry-run",
                "--locked",
                "-p",
                "rho-providers",
            ),
        )
        self.assertIn("--config", commands[0])
        self.assertIn(
            'patch.crates-io.rho-sdk.path="crates/rho-sdk"',
            commands[0],
        )


class BoundaryFixtureTests(unittest.TestCase):
    # Covers: consumer importing an unpublished export fails without workspace patch
    # Owner: release packaging scripts

    def test_fixture_missing_export_fails_without_workspace_patch(self) -> None:
        prep.run_boundary_fixture(ROOT / "fixtures" / "publish-boundary")


if __name__ == "__main__":
    unittest.main()
