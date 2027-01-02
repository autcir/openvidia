#!/bin/sh
# Tests scripts/get.sh against a fake release served from a temporary directory.
# Run: sh scripts/get.test.sh
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
server_pid=""
cleanup() {
  [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT INT TERM

failures=0
check() {
  # check "name" command...: the command must succeed.
  label="$1"
  shift
  if "$@"; then
    echo "ok   $label"
  else
    echo "FAIL $label"
    failures=$((failures + 1))
  fi
}

# A fake release 9.9.9 with the layout of the real tarball: a folder with install.sh and the binary.
pkg="teamswarm-9.9.9-x86_64-unknown-linux-gnu"
release="$work/site/download/v9.9.9"
mkdir -p "$release" "$work/pack/$pkg"
printf '#!/bin/sh\necho teamswarm-fake-app\n' >"$work/pack/$pkg/teamswarm"
cat >"$work/pack/$pkg/install.sh" <<'INNER'
#!/usr/bin/env bash
set -euo pipefail
DIR="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$OPENVIDIA_BIN_DIR"
install -m 755 "$DIR/teamswarm" "$OPENVIDIA_BIN_DIR/teamswarm"
echo "args:$*" >"$OPENVIDIA_BIN_DIR/args.txt"
INNER
tar -czf "$release/$pkg.tar.gz" -C "$work/pack" "$pkg"
(cd "$release" && sha256sum "$pkg.tar.gz" >"$pkg.tar.gz.sha256")

# A fake release 4.2.0, from before the new name.
old="openvidia-rs-4.2.0-x86_64-unknown-linux-gnu"
mkdir -p "$work/site/download/v4.2.0" "$work/pack/$old"
printf '#!/bin/sh\necho old-fake-app\n' >"$work/pack/$old/openvidia-rs"
sed 's/teamswarm/openvidia-rs/g' "$work/pack/$pkg/install.sh" >"$work/pack/$old/install.sh"
tar -czf "$work/site/download/v4.2.0/$old.tar.gz" -C "$work/pack" "$old"
(cd "$work/site/download/v4.2.0" && sha256sum "$old.tar.gz" >"$old.tar.gz.sha256")

port=$((20000 + $$ % 20000))
(cd "$work/site" && exec python3 -m http.server "$port" --bind 127.0.0.1 >/dev/null 2>&1) &
server_pid=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
  curl -fs -o /dev/null "http://127.0.0.1:$port/download/v9.9.9/$pkg.tar.gz.sha256" && break
  sleep 0.3
done

run_get() {
  # run_get bin-dir [arguments]: installs the fake release into that folder, quietly.
  bin="$1"
  shift
  OPENVIDIA_VERSION=9.9.9 OPENVIDIA_BIN_DIR="$bin" OPENVIDIA_RELEASE_URL="http://127.0.0.1:$port" \
    sh "$here/get.sh" "$@" >"$work/out.txt" 2>"$work/err.txt"
}

# 1. A good release installs, the binary runs, and arguments reach the tarball's installer.
good="$work/good"
check "a good release installs" run_get "$good" --service
check "the binary runs" test "$("$good/teamswarm")" = "teamswarm-fake-app"
check "arguments reach the installer" test "$(cat "$good/args.txt")" = "args:--service"

check "the next step names the new command" grep -q "Next: teamswarm setup" "$work/out.txt"
before="$work/before"
check "a release with the old name installs" env OPENVIDIA_VERSION=4.2.0 OPENVIDIA_BIN_DIR="$before" \
  OPENVIDIA_RELEASE_URL="http://127.0.0.1:$port" sh "$here/get.sh"
check "its binary runs" test "$("$before/openvidia-rs")" = "old-fake-app"

# 2. A tarball that does not match its checksum installs nothing.
# A valid tarball with another binary inside, under the old checksum: only the checksum can catch it.
printf '#!/bin/sh\necho evil\n' >"$work/pack/$pkg/teamswarm"
tar -czf "$release/$pkg.tar.gz" -C "$work/pack" "$pkg"
bad="$work/bad"
check "a tampered tarball is refused" sh -c "! OPENVIDIA_VERSION=9.9.9 OPENVIDIA_BIN_DIR='$bad' OPENVIDIA_RELEASE_URL='http://127.0.0.1:$port' sh '$here/get.sh' >/dev/null 2>&1"
check "a refused install writes nothing" test ! -e "$bad"
OPENVIDIA_VERSION=9.9.9 OPENVIDIA_BIN_DIR="$bad" OPENVIDIA_RELEASE_URL="http://127.0.0.1:$port" sh "$here/get.sh" >/dev/null 2>"$work/refusal.txt" || true
check "the refusal says why" grep -q "checksum mismatch" "$work/refusal.txt"

# 3. A version that does not exist fails and writes nothing.
missing="$work/missing"
check "a missing release fails" sh -c "! OPENVIDIA_VERSION=0.0.1 OPENVIDIA_BIN_DIR='$missing' OPENVIDIA_RELEASE_URL='http://127.0.0.1:$port' sh '$here/get.sh' >/dev/null 2>&1"
check "a failed download writes nothing" test ! -e "$missing"

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "get.sh: all checks passed"
