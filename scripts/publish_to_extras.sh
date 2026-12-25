#!/usr/bin/env bash
# Publishes one built Arch or Fedora package to mjiang-extras, and waits until
# its users can install it.
#
# Usage: scripts/publish_to_extras.sh PACKAGE
#
# Uploads PACKAGE to a draft release of mjiang-extras, whose workflow
# publish-release-package.yml signs it and commits the index that names it.
# Fails when that run fails, or when the public repository doesn't have the
# package in time. It can run again: it continues with the same PACKAGE.
#
# Environment: EXTRAS_TOKEN with `contents: write` on mjiang-extras,
# GITHUB_TOKEN to read its public workflow runs, and GITHUB_RUN_ID,
# GITHUB_RUN_ATTEMPT and GITHUB_API_URL as Actions sets them. EXTRAS_SITE and
# POLL_SECONDS are for trying this against a local copy.
set -euo pipefail
shopt -s inherit_errexit

extras=matthewyjiang/mjiang-extras
site="${EXTRAS_SITE:-https://repo.matthewyjiang.com}"
# A run that fails ends the wait at once, so this only ends one that hangs. The
# first two packages were live after 36 s and 120 s, 70 s of it waiting for a
# runner; the rest is room for a longer wait.
limit_seconds=1200

die() {
  echo "::error::$*" >&2
  exit 1
}

# curl that gives up on a connection where nothing arrives for a minute.
fetch() {
  curl -fsSL --connect-timeout 60 --speed-limit 1 --speed-time 60 "$@"
}

# api TOKEN METHOD PATH_OR_URL [curl args...]
api() {
  local token="$1" method="$2" url="$3"
  shift 3
  [[ "$url" == http* ]] || url="$GITHUB_API_URL/repos/$extras/$url"
  fetch -X "$method" -H "Authorization: Bearer $token" "$@" "$url"
}

# Prints the id of the release that holds this build, uploading it if none does.
# Drafts of other builds stay: a run may be publishing one right now. Drafts can
# share a tag, but only one of them can be published.
release_with_package() {
  local found id release
  found="$(api "$EXTRAS_TOKEN" GET "releases?per_page=100" |
    jq -c --arg tag "$file" '[.[] | select(.tag_name == $tag)]')"
  if jq -e --arg sha "$sha256" 'any(.[]; (.draft | not) and .body != $sha)' <<<"$found" >/dev/null; then
    die "$file is already published with other contents: raise pkgrel (Arch) or Release (Fedora)"
  fi
  # Signing replaces the unsigned upload, so either name will do.
  id="$(jq -r --arg sha "$sha256" --arg file "$file" --arg upload "$upload_name" '
    [.[] | select(.body == $sha and any(.assets[]; .state == "uploaded" and (.name == $file or .name == $upload)))]
    | sort_by(.draft)[0].id // empty' <<<"$found")"
  if [[ -n "$id" ]]; then
    echo "$id"
    return
  fi

  release="$(jq -n --arg tag "$file" --arg sha "$sha256" \
    '{tag_name: $tag, name: $tag, body: $sha, draft: true}' |
    api "$EXTRAS_TOKEN" POST releases -d @-)"
  api "$EXTRAS_TOKEN" POST "$(jq -r '.upload_url | sub("{.*"; "")' <<<"$release")?name=$upload_name" \
    -H "Content-Type: application/octet-stream" --data-binary "@$package" >/dev/null
  jq -r .id <<<"$release"
}

# Prints the checksum that the public index has for the package, if it names it.
indexed_sha256() {
  local primary
  if [[ "$file" == *.rpm ]]; then
    primary="$(fetch "$site/$dir/repodata/repomd.xml" | grep -o 'repodata/[^"]*-primary.xml.gz')"
    fetch "$site/$dir/$primary" | gzip -dc | awk -F'[<>]' -v href="href=\"$file\"" '
      /<checksum type="sha256" pkgid="YES">/ { sum = $3 }
      index($0, href) { print sum }'
  else
    fetch "$site/$dir/mjiang-extras.db" | tar -xzO "${file%-x86_64.pkg.tar.*}/desc" |
      sed -n '/^%SHA256SUM%$/{n;p}'
  fi
}

# Succeeds when the public index and the package behind it are the released ones.
# Otherwise says on stderr what is missing.
is_live() {
  local released indexed served
  released="$(api "$EXTRAS_TOKEN" GET "releases/$release_id" | jq -r --arg name "$file" \
    'select(.draft | not) | .assets[] | select(.name == $name) | .digest | ltrimstr("sha256:")')"
  if [[ -z "$released" ]]; then
    echo "release $release_id isn't published" >&2
    return 1
  fi
  indexed="$(indexed_sha256)"
  if [[ "$indexed" != "$released" ]]; then
    echo "the index has checksum '$indexed' for $file, not $released" >&2
    return 1
  fi
  served="$(fetch "$site/$dir/$file" | sha256sum | cut -d' ' -f1)"
  if [[ "$served" != "$released" ]]; then
    echo "$site/$dir/$file has checksum $served, not $released" >&2
    return 1
  fi
}

wait_until_live() {
  local run="" url="no run seen yet" missing=""
  while ((SECONDS < limit_seconds)); do
    if missing="$(is_live 2>&1)"; then
      echo "$file is live at $site/$dir/$file after $SECONDS s ($url)"
      return
    fi
    run="$(api "$GITHUB_TOKEN" GET \
      "actions/workflows/publish-release-package.yml/runs?event=repository_dispatch&per_page=20" |
      jq -c --arg title "Publish $file for $request" \
        '[.workflow_runs[] | select(.display_title == $title)][0] // empty')" || run=""
    if [[ -n "$run" ]]; then
      url="$(jq -r .html_url <<<"$run")"
      if [[ "$(jq -r '.status == "completed" and .conclusion != "success"' <<<"$run")" == true ]]; then
        die "mjiang-extras could not publish $file: $url"
      fi
    fi
    sleep "${POLL_SECONDS:-10}"
  done
  echo "$missing" >&2
  die "$file isn't live after $limit_seconds s: $url"
}

[[ $# -eq 1 && -f "$1" ]] || die "usage: scripts/publish_to_extras.sh PACKAGE"
package="$1"
file="$(basename -- "$package")"
upload_name="$file"
case "$file" in
  *.rpm)
    dir=fedora/x86_64
    # Signing changes an RPM, and the signed one takes the plain name.
    upload_name="unsigned-$file"
    ;;
  *.pkg.tar.*) dir=x86_64 ;;
  *) die "not an Arch or Fedora package: $file" ;;
esac
sha256="$(sha256sum < "$package" | cut -d' ' -f1)"
request="$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"

release_id="$(release_with_package)"
jq -n --arg file "$file" --arg sha256 "$sha256" --arg release_id "$release_id" --arg request "$request" \
  '{event_type: "publish-release-package", client_payload: $ARGS.named}' |
  api "$EXTRAS_TOKEN" POST dispatches -d @-
echo "Asked mjiang-extras to publish $file from release $release_id"
wait_until_live
