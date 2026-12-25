#!/usr/bin/env bash
# Publish workspace crates in dependency order from an exact commit.
#
# crates.io cannot roll back a successful publish. This script fails closed:
# it never continues past the first failed package and never mutates GitHub
# releases. Callers should only publish draft GitHub releases after this
# script succeeds for the same candidate SHA.
#
# A rerun finishes what is left: versions that are already on crates.io are kept.
#
# scripts/crate_publish_prep.py asks crates.io. It tells "not published" from
# "no answer", which stops this script, and picks the path patches for dry runs.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
  cat <<'EOF'
Usage: scripts/publish_workspace_crates.sh --sha <full-sha> [--sdk] [--tools] [--providers] [--protocol] [--a2ui] [--browser] [--app] [--dry-run]

  --sha <full-sha>  Exact 40-character commit that must be checked out
  --sdk             Publish rho-sdk
  --tools           Publish rho-agent-tools
  --providers       Publish rho-providers
  --protocol        Publish rho-protocol
  --a2ui            Publish rho-a2ui
  --browser         Publish rho-browser
  --app             Publish rho-protocol, rho-agent-tools, rho-providers, then rho-coding-agent
  --dry-run         Validate packages without publishing
EOF
}

sha=""
publish_sdk=false
publish_tools=false
publish_providers=false
publish_protocol=false
publish_a2ui=false
publish_browser=false
publish_app=false
dry_run=false

while [[ $# -gt 0 ]]; do
  case "$1" in
    --sha)
      sha="${2:-}"
      shift 2
      ;;
    --sdk)
      publish_sdk=true
      shift
      ;;
    --tools)
      publish_tools=true
      shift
      ;;
    --providers)
      publish_providers=true
      shift
      ;;
    --protocol)
      publish_protocol=true
      shift
      ;;
    --a2ui)
      publish_a2ui=true
      shift
      ;;
    --browser)
      publish_browser=true
      shift
      ;;
    --app)
      publish_tools=true
      publish_providers=true
      publish_protocol=true
      publish_app=true
      shift
      ;;
    --dry-run)
      dry_run=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ -z "$sha" ]]; then
  echo "--sha is required" >&2
  usage >&2
  exit 2
fi

if [[ ! "$sha" =~ ^[0-9a-f]{40}$ ]]; then
  echo "Candidate SHA must be a full lowercase commit SHA" >&2
  exit 1
fi

if [[ "$publish_sdk" != true && "$publish_tools" != true && "$publish_providers" != true && "$publish_protocol" != true && "$publish_a2ui" != true && "$publish_browser" != true && "$publish_app" != true ]]; then
  echo "Select at least one of --sdk, --tools, --providers, --protocol, --a2ui, --browser, or --app" >&2
  exit 2
fi

actual_sha="$(git rev-parse HEAD)"
if [[ "$actual_sha" != "$sha" ]]; then
  echo "Checked out $actual_sha instead of requested $sha" >&2
  exit 1
fi

if [[ -z "${CARGO_REGISTRY_TOKEN:-}" && "$dry_run" != true ]]; then
  echo "CARGO_REGISTRY_TOKEN is required for publication" >&2
  exit 1
fi

publish_flags=(--locked)
if [[ "$dry_run" == true ]]; then
  publish_flags+=(--dry-run)
else
  publish_flags+=(--token "$CARGO_REGISTRY_TOKEN")
fi

metadata="$(cargo metadata --format-version 1 --no-deps)"
crate_version() {
  local name="$1"
  python3 -c 'import json,sys; name=sys.argv[1]; data=json.load(sys.stdin); print(next(p["version"] for p in data["packages"] if p["name"]==name))' "$name" <<<"$metadata"
}

sdk_version="$(crate_version rho-sdk)"
tools_version="$(crate_version rho-agent-tools)"
providers_version="$(crate_version rho-providers)"
protocol_version="$(crate_version rho-protocol)"
a2ui_version="$(crate_version rho-a2ui)"
browser_version="$(crate_version rho-browser)"
app_version="$(crate_version rho-coding-agent)"

prep="$root/scripts/crate_publish_prep.py"

# Publishes one crate. crates.io's own word that it already has this very version
# counts as published: the index can lag behind it. Any other failure stops.
upload_crate() {
  local name="$1"
  local version="$2"
  local log
  log="$(mktemp)"
  # Without colors, so the messages below can be matched.
  if CARGO_TERM_COLOR=never cargo publish "${publish_flags[@]}" -p "$name" 2>&1 | tee "$log"; then
    rm -f "$log"
    return 0
  fi
  # cargo's own check before the upload, then the answer to the upload.
  if grep -qF "crate ${name}@${version} already exists on" "$log" ||
    { grep -qF "failed to publish ${name} v${version} to registry" "$log" &&
      grep -qF "crate version \`${version}\` is already uploaded" "$log"; }; then
    rm -f "$log"
    echo "${name}@${version} already published; reusing existing crate"
    return 0
  fi
  rm -f "$log"
  # cargo can also fail after the upload, while it waits for the index.
  echo "cargo publish failed for ${name}@${version}, which may still be uploaded. Fix the cause above, if any, and rerun: a version that is out is kept." >&2
  exit 1
}

publish_crate() {
  local name="$1"
  local version="$2"
  local answer flags
  local validation_flags=()

  # Exact crate versions are immutable on crates.io. Skip packaging work when
  # the version is already public so a later app/providers release cannot fail
  # by re-verifying drifted workspace sources under an already-shipped version.
  answer="$(python3 "$prep" --is-published "$name" "$version")" || exit 1
  if [[ "$answer" == published ]]; then
    echo "${name}@${version} already published; reusing existing crate"
    return 0
  fi

  if [[ "$dry_run" == true ]]; then
    flags="$(python3 "$prep" --print-cargo-config "$name")" || exit 1
    if [[ -n "$flags" ]]; then
      mapfile -t validation_flags <<<"$flags"
    fi
  else
    python3 "$prep" --wait-for-dependencies "$name" || exit 1
  fi

  echo "Validating ${name} ${version} at ${sha}"
  cargo publish --dry-run --locked -p "$name" "${validation_flags[@]}"
  if [[ "$dry_run" == true ]]; then
    echo "Dry-run complete for ${name}"
    return 0
  fi

  echo "Publishing ${name} ${version}"
  upload_crate "$name" "$version"
}

# In dependency order: a real publish resolves the crates before it from
# crates.io.
if [[ "$publish_sdk" == true ]]; then
  publish_crate rho-sdk "$sdk_version"
fi
if [[ "$publish_protocol" == true ]]; then
  publish_crate rho-protocol "$protocol_version"
fi
if [[ "$publish_a2ui" == true ]]; then
  publish_crate rho-a2ui "$a2ui_version"
fi
if [[ "$publish_browser" == true ]]; then
  publish_crate rho-browser "$browser_version"
fi
if [[ "$publish_tools" == true ]]; then
  publish_crate rho-agent-tools "$tools_version"
fi
if [[ "$publish_providers" == true ]]; then
  publish_crate rho-providers "$providers_version"
fi
if [[ "$publish_app" == true ]]; then
  publish_crate rho-coding-agent "$app_version"
fi

echo "Workspace crate publication finished for ${sha}"
