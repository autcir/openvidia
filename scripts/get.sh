#!/bin/sh
# Installs TeamSwarm from a GitHub release in one command, without root:
#
#   curl -fsSL https://raw.githubusercontent.com/autcir/teamswarm/main/scripts/get.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/autcir/teamswarm/main/scripts/get.sh | sh -s -- --service
#
# It downloads the Linux x86_64 tarball of the latest release (or OPENVIDIA_VERSION), checks it against the
# release's .sha256 file, unpacks it in a temporary folder and runs the install.sh inside it, which puts
# teamswarm in ~/.local/bin (OPENVIDIA_BIN_DIR) and the systemd user unit in ~/.config. Arguments go to that
# install.sh: --service also enables and restarts the user service. Nothing is installed when the checksum differs.
#
# Releases before 5.0 have the old name, openvidia-rs: they are still found when you ask for one.
#
# Environment: OPENVIDIA_VERSION (for example 5.0.0), OPENVIDIA_RELEASE_URL (default
# https://github.com/autcir/teamswarm/releases, for mirrors and tests).
#
# The whole script is one function called on the last line, so a download cut short runs nothing.
set -eu

main() {
  repo_url="${OPENVIDIA_RELEASE_URL:-https://github.com/autcir/teamswarm/releases}"

  [ "$(uname -s)" = "Linux" ] || fail "this installer is for Linux (this is $(uname -s)); Windows has install.ps1 in the zip of the release."
  case "$(uname -m)" in
    x86_64 | amd64) ;;
    *) fail "the release has x86_64 builds only (this is $(uname -m))." ;;
  esac
  for tool in curl sha256sum tar bash; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is needed and was not found."
  done

  version="${OPENVIDIA_VERSION:-}"
  if [ -z "$version" ]; then
    # /releases/latest redirects to /releases/tag/vX.Y.Z.
    final="$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repo_url/latest")" || fail "could not find the latest release."
    version="${final##*/v}"
  fi
  version="${version#v}"
  [ -n "$version" ] || fail "no release version found."

  target="x86_64-unknown-linux-gnu"
  command="teamswarm"
  case "$version" in [0-4].*) command="openvidia-rs" ;; esac
  name="$command-$version-$target"
  base="$repo_url/download/v$version"
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT INT TERM

  say "Downloading TeamSwarm $version"
  curl -fSL --progress-bar -o "$work/$name.tar.gz" "$base/$name.tar.gz" || fail "could not download $base/$name.tar.gz"
  curl -fsSL -o "$work/$name.tar.gz.sha256" "$base/$name.tar.gz.sha256" || fail "could not download the checksum file."

  expected="$(cut -d ' ' -f 1 "$work/$name.tar.gz.sha256" | head -n 1)"
  [ -n "$expected" ] || fail "the checksum file is empty."
  actual="$(sha256sum "$work/$name.tar.gz" | cut -d ' ' -f 1)"
  [ "$expected" = "$actual" ] || fail "checksum mismatch for $name.tar.gz: expected $expected, got $actual. Nothing was installed."
  say "Checksum matches"

  tar -xzf "$work/$name.tar.gz" -C "$work"
  [ -f "$work/$name/install.sh" ] || fail "the tarball has no $name/install.sh."
  bash "$work/$name/install.sh" "$@"

  say "TeamSwarm $version installed. Next: $command setup"
}

say() { printf '%s\n' "$*"; }
fail() { printf 'get.sh: %s\n' "$*" >&2; exit 1; }

main "$@"
