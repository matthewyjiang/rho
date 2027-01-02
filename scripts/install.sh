#!/usr/bin/env sh
set -eu

REPO="matthewyjiang/rho"
BIN_NAME="rho"
INSTALL_DIR="${RHO_INSTALL_DIR:-$HOME/.local/bin}"
VERSION="${RHO_VERSION:-latest}"

need_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "error: required command not found: $1" >&2
    exit 1
  fi
}

platform() {
  os="$(uname -s)"
  arch="$(uname -m)"

  case "$os" in
    Linux) os="unknown-linux-gnu" ;;
    Darwin) os="apple-darwin" ;;
    *)
      echo "error: unsupported OS: $os" >&2
      exit 1
      ;;
  esac

  case "$arch" in
    x86_64|amd64) arch="x86_64" ;;
    arm64|aarch64) arch="aarch64" ;;
    *)
      echo "error: unsupported architecture: $arch" >&2
      exit 1
      ;;
  esac

  # A Rosetta-translated shell on Apple Silicon reports x86_64. The arm64
  # binary runs natively there. Intel Macs lack this sysctl and print nothing.
  if [ "$os-$arch" = "apple-darwin-x86_64" ] &&
    [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = "1" ]; then
    arch="aarch64"
  fi

  target="$arch-$os"

  case "$target" in
    x86_64-unknown-linux-gnu|aarch64-apple-darwin)
      printf '%s' "$target"
      ;;
    *)
      echo "error: no prebuilt binary is available for $target" >&2
      # Any complete release has the Linux build.
      tag="$(release_tag rho-x86_64-unknown-linux-gnu.tar.gz)" || exit 1
      echo "       build it from source with Cargo instead:" >&2
      echo "       cargo install --git https://github.com/$REPO --tag $tag --locked rho-coding-agent" >&2
      exit 1
      ;;
  esac
}

# wget that tries once and waits at most 10 s for an answer, where this wget has
# -T: BusyBox can be built without it.
wget_once() {
  case "$(wget --help 2>&1)" in
    *-T*) wget -t 1 -T 10 "$@" ;;
    *) wget -t 1 "$@" ;;
  esac
}

# Where GitHub's website redirects $1 to; nothing without a redirect. The website
# does not count against the API's limit of 60 requests an hour per address. It
# gets 10 s, as in rho; then the API is asked.
redirect_target() {
  if command -v curl >/dev/null 2>&1; then
    curl --head --max-time 10 --proto '=https' --tlsv1.2 --silent --output /dev/null \
      --write-out '%{redirect_url}' "$1"
  else
    # It follows the redirect; the first one it prints is the answer.
    wget_once --spider --server-response "$1" 2>&1 |
      sed -n 's/^ *[Ll]ocation: *\([^ ]*\).*/\1/p' | sed -n 1p
  fi
}

# Whether the release file $1 can be downloaded.
file_exists() {
  if command -v curl >/dev/null 2>&1; then
    curl --head --fail --max-time 10 --location --proto '=https' --tlsv1.2 --silent --output /dev/null "$1"
  else
    wget_once -q --spider "$1"
  fi
}

# Prints the API's answer to $1, or says why there is none and fails.
github_api() {
  api_headers="$(mktemp)"
  api_errors="$(mktemp)"
  if command -v curl >/dev/null 2>&1; then
    curl --fail --location --proto '=https' --tlsv1.2 --silent --show-error \
      --connect-timeout 10 --speed-limit 1 --speed-time 10 --suppress-connect-headers --dump-header "$api_headers" \
      -H 'User-Agent: rho-installer' "$1" 2>"$api_errors" && api_status=0 || api_status=$?
  else
    # wget prints the headers among its messages.
    wget_once --server-response --header='User-Agent: rho-installer' "$1" -O - \
      2>"$api_errors" && api_status=0 || api_status=$?
    cat "$api_errors" >"$api_headers"
  fi
  if [ "$api_status" -ne 0 ]; then
    lookup_failure "$api_headers" "$(transfer_error "$api_errors")" >&2
  fi
  rm -f "$api_headers" "$api_errors"
  return "$api_status"
}

# What curl or wget says went wrong in its messages, file $1. Both put the cause
# of a certificate failure before general advice.
transfer_error() {
  cause="$(sed -n -e 's/^curl: ([0-9]*) //p' -e 's/^ERROR: \(.*[^:]\):*$/\1/p' "$1" | sed -n 1p)"
  [ -n "$cause" ] || cause="$(sed -e '/^ *$/d' -e '/^Giving up\.$/d' "$1" | tail -n 1)"
  printf '%s' "$cause"
}

# The value of header $2 in the headers file $1.
header() {
  tr -d '\r' <"$1" | tr 'A-Z' 'a-z' | sed -n "s/^ *$2: *//p" | tail -n 1
}

# Says why GitHub gave no release, as `rho update` does: from the answer's
# headers in file $1, and curl's or wget's own error $2.
lookup_failure() {
  status="$(tr -d '\r' <"$1" | sed -n 's/^ *HTTP\/[0-9.]* \([0-9][0-9]*\).*/\1/p' | tail -n 1)"
  retry_after="$(header "$1" retry-after)"
  limited=no
  until=""
  case "$status" in
    403 | 429)
      if [ "$(header "$1" x-ratelimit-remaining)" = 0 ]; then
        limited=yes
        until="$(header "$1" x-ratelimit-reset)"
      elif [ -n "$retry_after" ]; then
        limited=yes
      fi
      ;;
  esac
  if [ "$limited" = yes ]; then
    case "$until$retry_after" in
      '' | *[!0-9]*) ;;
      *) [ -n "$until" ] || until="$(expr "$(date +%s)" + "$retry_after")" ;;
    esac
    echo "error: GitHub's hourly limit for this network address is used up. Try again $(try_again "$until")"
    return
  fi
  case "$status" in
    '') echo "error: Can't reach GitHub ($2). Check this machine's internet connection, proxy or firewall, then try again" ;;
    2*) echo "error: GitHub's answer could not be read ($2). Try again later" ;;
    *) echo "error: GitHub answered $status. Try again later" ;;
  esac
}

# The Unix time $1 as a local time of day, rounded up to the minute.
try_again() {
  case "$1" in
    '' | *[!0-9]*) echo "in an hour"; return ;;
  esac
  minute="$(($1 + 59))"
  # GNU and BusyBox take -d, macOS -r.
  { date -d "@$minute" '+after %H:%M (UTC%z)' 2>/dev/null ||
    date -r "$minute" '+after %H:%M (UTC%z)' 2>/dev/null ||
    echo "in an hour"; } | sed 's/\([0-9][0-9]\))$/:\1)/'
}

# The first published rho release in the API's list on stdin, newest first,
# that has the files $1 and $2.
first_complete_release() {
  tr -d ' \t\r\n' |
    sed 's/"tag_name":/\
"tag_name":/g' |
    while IFS= read -r release || [ -n "$release" ]; do
      case "$release" in
        *'"draft":true'* | *'"prerelease":true'*) continue ;;
        '"tag_name":"rho-coding-agent-v'*"\"name\":\"$1\""*) ;;
        *) continue ;;
      esac
      case "$release" in
        *"\"name\":\"$2\""*)
          printf '%s\n' "$release" | sed -n 's/^"tag_name":"\([^"]*\)".*/\1/p'
          break
          ;;
      esac
    done
}

# The tag of the release to install, which has $1 and its checksum. For the
# latest, GitHub's website is asked first and the API only when that names no
# complete rho release, as crates/rho/internal/rho-daemon-link/src/release_lookup.rs does.
release_tag() {
  asset="$1"
  downloads="https://github.com/$REPO/releases/download"
  case "$VERSION" in
    latest)
      location="$(redirect_target "https://github.com/$REPO/releases/latest")" || location=""
      tag="${location##*/}"
      case "$tag" in
        rho-coding-agent-v*)
          if file_exists "$downloads/$tag/$asset" && file_exists "$downloads/$tag/$asset.sha256"; then
            printf '%s' "$tag"
            return
          fi
          ;;
      esac
      releases="$(github_api "https://api.github.com/repos/$REPO/releases?per_page=100")" || return 1
      tag="$(printf '%s' "$releases" | first_complete_release "$asset" "$asset.sha256")"
      if [ -z "$tag" ]; then
        echo "error: GitHub lists no rho-coding-agent release with the files this machine needs, $asset and $asset.sha256" >&2
        return 1
      fi
      printf '%s' "$tag"
      return
      ;;
    rho-coding-agent-*) tag="$VERSION" ;;
    [0-9]*.[0-9]*.[0-9]*) tag="rho-coding-agent-v$VERSION" ;;
    *) tag="rho-coding-agent-$VERSION" ;;
  esac
  # A pinned release is not looked up: its download says what is wrong.
  printf '%s' "$tag"
}

asset_url() {
  asset="rho-$1.tar.gz"
  tag="$(release_tag "$asset")" || return 1
  printf 'https://github.com/%s/releases/download/%s/%s' "$REPO" "$tag" "$asset"
}

# Applies RHO_CREDENTIAL_STORE when set. Otherwise prints the "unset" note only
# when install_state is `fresh` (no rho binary at the install path before this
# run) and no backend choice is saved. Updates stay quiet: telling whether an
# older install holds OS-store logins would mean reading the keyring, which can
# prompt, and the first /login still asks while no choice is saved.
configure_credential_store() {
  rho_bin="$1"
  install_state="$2"

  if [ -z "${RHO_CREDENTIAL_STORE:-}" ]; then
    if [ "$install_state" = fresh ] &&
      [ "$("$rho_bin" credential-store status 2>/dev/null)" = unset ]; then
      echo "note: credential store left unset (OS default until first login)." >&2
      echo "      choose a backend at first /login, or run:" >&2
      echo "      '$rho_bin credential-store set os|file'" >&2
    fi
    return
  fi

  if [ "$RHO_CREDENTIAL_STORE" = "file" ] &&
    ! "$rho_bin" credential-store probe file; then
    echo "error: local file credential storage is unavailable" >&2
    return 1
  fi
  if ! "$rho_bin" credential-store set "$RHO_CREDENTIAL_STORE"; then
    echo "error: failed to set credential store to $RHO_CREDENTIAL_STORE" >&2
    return 1
  fi
}

# Puts the program $1 at $2 in one step, once it runs there: an install that
# fails or ends early leaves the rho that was there, and one that runs keeps
# its file. Not checked where it was unpacked, which may be mounted noexec.
put_in_place() {
  staged="$(mktemp "$2.new.XXXXXX")" || return 1
  cp "$1" "$staged" && chmod 0755 "$staged" || return 1
  if ! "$staged" --version >/dev/null; then
    echo "error: the downloaded rho could not run on this machine; nothing was changed. For other ways to install Rho, see https://matthewyjiang.github.io/rho/installation" >&2
    return 1
  fi
  mv -f "$staged" "$2" && staged=""
}

# Installer entry point. Function-only tests source the lines above this marker.
need_cmd uname
need_cmd mktemp
need_cmd tar
need_cmd mkdir
need_cmd chmod

if command -v curl >/dev/null 2>&1; then
  download() { curl --fail --location --proto '=https' --tlsv1.2 --silent --show-error "$1" --output "$2"; }
  download_archive() {
    if [ -t 2 ]; then
      curl --fail --location --proto '=https' --tlsv1.2 --progress-bar --show-error "$1" --output "$2"
    else
      download "$1" "$2"
    fi
  }
elif command -v wget >/dev/null 2>&1; then
  download() { wget -q "$1" -O "$2"; }
  download_archive() {
    if [ -t 2 ]; then
      wget -O "$2" "$1"
    else
      download "$1" "$2"
    fi
  }
else
  echo "error: required command not found: curl or wget" >&2
  exit 1
fi

target="$(platform)"
url="$(asset_url "$target")"
tmp="$(mktemp -d)"
staged=""
trap 'rm -rf "$tmp" ${staged:+"$staged"}' EXIT
# A trap that doesn't exit would let the script go on.
trap 'exit 130' INT
trap 'exit 143' TERM

archive="$tmp/rho.tar.gz"
echo "downloading $url..."
download_archive "$url" "$archive" || {
  echo "error: failed to download $url" >&2
  echo "       check that the release exists and has a file for $target" >&2
  exit 1
}

checksum="$tmp/rho.tar.gz.sha256"
download "$url.sha256" "$checksum" || {
  echo "error: failed to download required checksum: $url.sha256" >&2
  exit 1
}
read -r expected _ < "$checksum"
if command -v sha256sum >/dev/null 2>&1; then
  actual_line="$(sha256sum "$archive")"
elif command -v shasum >/dev/null 2>&1; then
  actual_line="$(shasum -a 256 "$archive")"
else
  echo "error: sha256sum or shasum is required to verify the downloaded archive" >&2
  exit 1
fi
actual="${actual_line%% *}"
if [ -z "$expected" ] || [ "$actual" != "$expected" ]; then
  echo "error: checksum verification failed for $url" >&2
  exit 1
fi

tar -xzf "$archive" -C "$tmp"
mkdir -p "$INSTALL_DIR"
install_path="$INSTALL_DIR/$BIN_NAME"
if [ -e "$install_path" ]; then
  install_state=update
else
  install_state=fresh
fi

put_in_place "$tmp/$BIN_NAME" "$install_path"
echo "rho installed to $install_path"
configure_credential_store "$install_path" "$install_state"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *) echo "note: add $INSTALL_DIR to your PATH to run rho from anywhere" ;;
esac
