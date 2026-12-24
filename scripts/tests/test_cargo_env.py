from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

MANIFEST = """\
[package]
name = "cargo-env-probe"
version = "0.0.0"
edition = "2021"

[lib]
path = "lib.rs"

[workspace]
"""

# Writes where Rho would, as a unit test that opens a default store does.
PROBE = """\
#[test]
fn writes_the_rho_home() {
    let home = std::path::PathBuf::from(std::env::var_os("RHO_HOME").unwrap());
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("store"), std::env::var("RHO_CREDENTIAL_STORE").unwrap()).unwrap();
}
"""


class CargoEnvTests(unittest.TestCase):
    # Covers: a shell that a Rho session starts exports the session's own
    # RHO_HOME, and tests run from it wrote the developer's real data.
    # Owner: .cargo/config.toml, run through the real cargo.
    def test_exported_rho_home_does_not_reach_tests(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            checkout = Path(directory).resolve() / "checkout"
            exported = Path(directory).resolve() / "exported"
            exported.mkdir()
            (checkout / ".cargo").mkdir(parents=True)
            shutil.copy(ROOT / ".cargo/config.toml", checkout / ".cargo")
            (checkout / "Cargo.toml").write_text(MANIFEST)
            (checkout / "lib.rs").write_text(PROBE)

            result = subprocess.run(
                ["cargo", "test", "--offline", "--lib"],
                cwd=checkout,
                env={
                    **os.environ,
                    "CARGO_TARGET_DIR": str(checkout / "target"),
                    "RHO_HOME": str(exported),
                    "RHO_CREDENTIAL_STORE": "os",
                },
                capture_output=True,
                text=True,
                check=False,
            )

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(list(exported.iterdir()), [])
            self.assertEqual(
                (checkout / "target/rho-home/store").read_text(), "file"
            )


if __name__ == "__main__":
    unittest.main()
