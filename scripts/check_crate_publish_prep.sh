#!/usr/bin/env bash
# Verify the library crates can be packaged for crates.io.
#
# scripts/crate_publish_prep.py says which dependencies come from crates.io and
# which from this checkout.
# Release publication still publishes in dependency order via
# scripts/publish_workspace_crates.sh.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

python3 scripts/crate_publish_prep.py
