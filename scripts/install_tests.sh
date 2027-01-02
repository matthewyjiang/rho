#!/usr/bin/env sh
set -eu

repo_root="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
fixtures="$repo_root/fixtures/install"
archive="rho-aarch64-apple-darwin.tar.gz"
checksum="$archive.sha256"

function_file="$(mktemp)"
trap 'rm -f "$function_file"' EXIT INT TERM
sed '/^# Installer entry point\./,$d' "$repo_root/scripts/install.sh" > "$function_file"
# shellcheck source=install.sh
. "$function_file"

# Minimal Fedora installations may not include awk. Fail if installer logic calls it.
awk() {
  echo "error: installer must not require awk" >&2
  return 127
}

assert_eq() {
  expected="$1"
  actual="$2"
  description="$3"
  if [ "$actual" != "$expected" ]; then
    echo "error: $description: expected '$expected', got '$actual'" >&2
    exit 1
  fi
}

# Lookup rows: what the website's Latest names ("none": no answer), which release
# has its files there, what the API answers, the pinned version, and the tag to
# install ("fails" when there is none).
redirect_target() {
  [ "$latest" != none ] && printf 'https://github.com/%s/releases/tag/%s' "$REPO" "$latest"
}
file_exists() {
  case "$1" in *"/$with_files/$archive" | *"/$with_files/$checksum") ;; *) return 1 ;; esac
}
github_api() {
  case "$api" in list) cat "$fixtures/releases.json" ;; *) return 1 ;; esac
}
v() { printf 'rho-coding-agent-v%s' "$1"; }
for row in \
  "$(v 1.5.0) $(v 1.5.0) down latest $(v 1.5.0)" \
  "rho-protocol-v9.0.0 - list latest $(v 1.4.1)" \
  "$(v 1.5.0) - list latest $(v 1.4.1)" \
  "none - list latest $(v 1.4.1)" \
  "rho-protocol-v9.0.0 - down latest fails" \
  "none - down 1.5.0 $(v 1.5.0)" \
  "none - down v1.5.0 $(v 1.5.0)"; do
  # shellcheck disable=SC2086 # split the row into fields
  set -- $row
  latest="$1" with_files="$2" api="$3" VERSION="$4"
  actual="$(release_tag "$archive")" || actual=fails
  assert_eq "$5" "$actual" "release for $row"
done

# Failure rows: the answer's status, x-ratelimit-remaining, x-ratelimit-reset and
# retry-after ("-" leaves one out), and the start of what the installer says. Only
# an answer that says it is the limit is called one: a proxy answers 403 too.
headers_file="$(mktemp)"
for row in \
  "403 0 1798060441 - after 02:45 (UTC+05:30)" \
  "429 0 - - in an hour" \
  "403 - - 60 after" \
  "403 0 - 60 after" \
  "429 - - Wed,23:00 in an hour" \
  "200 - - - could not be read" \
  "403 - - - 403" \
  "502 - - - 502"; do
  # shellcheck disable=SC2086 # split the row into fields
  set -- $row
  {
    printf 'HTTP/2 %s \r\n' "$1"
    [ "$2" = - ] || printf 'X-RateLimit-Remaining: %s\r\n' "$2"
    [ "$3" = - ] || printf 'x-ratelimit-reset: %s\r\n' "$3"
    [ "$4" = - ] || printf 'retry-after: %s\r\n' "$4"
  } >"$headers_file"
  shift 4
  said="$(export TZ=IST-5:30; lookup_failure "$headers_file" "cut off")"
  case "$said" in
    *"Try again $*"* | *"GitHub answered $*."* | *"$* (cut off)"*) ;;
    *) echo "error: failure for $row: $said" >&2; exit 1 ;;
  esac
done

# Covers: the cause is what went wrong, not the advice curl and wget end with.
for cause in \
  "curl: (60) SSL certificate problem: self-signed certificate" \
  "ERROR: cannot verify github.com's certificate, issued by 'CN=proxy':" \
  "wget: bad address 'github.com'"; do
  case "$cause" in wget*) advice="" ;; *) advice="To connect insecurely, turn verification off." ;; esac
  printf '%s\n%s\n' "$cause" "$advice" >"$headers_file"
  expected="${cause#curl: (60) }"
  expected="${expected#ERROR: }"
  assert_eq "${expected%:}" "$(transfer_error "$headers_file")" "cause in $cause"
done
rm -f "$headers_file"

# Platform rows: uname -s, uname -m, sysctl.proc_translated, expected target.
# "none" means the sysctl is absent; "unsupported" means platform exits 1.
for row in \
  "Linux x86_64 none x86_64-unknown-linux-gnu" \
  "Darwin arm64 none aarch64-apple-darwin" \
  "Darwin x86_64 1 aarch64-apple-darwin" \
  "Darwin x86_64 none unsupported"; do
  # shellcheck disable=SC2086 # split the row into fields
  set -- $row
  actual="$(
    uname() { case "$1" in -s) echo "$stub_os" ;; -m) echo "$stub_arch" ;; esac; }
    sysctl() { [ "$stub_translated" != none ] && echo "$stub_translated"; }
    stub_os="$1" stub_arch="$2" stub_translated="$3"
    (platform) 2>/dev/null || echo unsupported
  )"
  assert_eq "$4" "$actual" "platform for $row"
done

credential_command_log="$(mktemp)"
record_credential_command() {
  printf '%s\n' "$*" >> "$credential_command_log"
}
RHO_CREDENTIAL_STORE=file configure_credential_store record_credential_command update
assert_eq "credential-store probe file
credential-store set file" "$(cat "$credential_command_log")" \
  "non-interactive credential-store override"
rm -f "$credential_command_log"
unset RHO_CREDENTIAL_STORE

# Without RHO_CREDENTIAL_STORE the installer only reads the saved choice and
# notes it when unset on a fresh install; updates and saved choices stay quiet.
saved_status="unset"
stub_rho() {
  printf '%s\n' "$*" >> "$credential_command_log"
  printf '%s\n' "$saved_status"
}
for row in \
  "fresh unset note" \
  "update unset quiet" \
  "fresh file quiet" \
  "update os quiet"; do
  # shellcheck disable=SC2086 # split the row into fields
  set -- $row
  saved_status="$2"
  credential_command_log="$(mktemp)"
  note="$(configure_credential_store stub_rho "$1" 2>&1)"
  shown=quiet
  if [ -n "$note" ]; then
    shown=note
  fi
  assert_eq "$3" "$shown" "credential-store note for $row"
  case "$(cat "$credential_command_log")" in
    *"credential-store set"*) echo "error: $row must not change the credential store" >&2; exit 1 ;;
  esac
  rm -f "$credential_command_log"
done

# Covers: a rho that doesn't run never takes the place of one that does, and one
# that runs takes it even while the old one is running. A shell stands in for the
# old one: `sleep` can be a link to a program that goes by the name it runs under.
install_dir="$(mktemp -d)"
cp "$(command -v sh)" "$install_dir/rho"
"$install_dir/rho" -c 'while :; do sleep 1; done' &
running=$!
for row in "1 kept" "0 replaced"; do
  # shellcheck disable=SC2086 # split the row into fields
  set -- $row
  printf '#!/bin/sh\nexit %s\n' "$1" >"$install_dir/downloaded"
  staged=""
  put_in_place "$install_dir/downloaded" "$install_dir/rho" 2>/dev/null || rm -f "$staged"
  cmp -s "$install_dir/downloaded" "$install_dir/rho" && now=replaced || now=kept
  assert_eq "$2" "$now" "installed rho when the new one exits with $1"
done
kill "$running"
rm -rf "$install_dir"

# Linux CI has PowerShell too. On Windows a test of the rho crate runs these.
if command -v pwsh >/dev/null 2>&1; then
  pwsh -NoProfile -File "$repo_root/scripts/install_tests.ps1"
fi

printf '%s\n' "install parser tests passed"
