#!/bin/sh
# Tests what the two installers do to a systemd unit that is already there. Everything runs in a
# temporary home, with a fake cargo and a fake binary; systemctl is never called.
# Run: sh scripts/install-unit.test.sh
set -eu

here="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
check() {
  label="$1"
  shift
  if "$@"; then
    echo "ok   $label"
  else
    echo "FAIL $label"
    failures=$((failures + 1))
  fi
}
backups() { find "$units" -maxdepth 1 -name 'openvidia-rs.service.bak-*' | wc -l | tr -d ' '; }

# The release package: installer, binary and unit in one folder.
mkdir -p "$work/package" "$work/bin"
cp "$here/packaging/rust/install.sh" "$here/packaging/systemd/openvidia-rs.service" "$work/package/"
printf '#!/bin/sh\n' >"$work/package/openvidia-rs"

# The source tree: the same layout as the repository, with a cargo that builds nothing.
mkdir -p "$work/source/packaging/systemd" "$work/source/rust/target/release" "$work/source/rust/crates/ov-app/web/assets"
cp "$here/install.sh" "$work/source/"
cp "$here/packaging/systemd/openvidia-rs.service" "$work/source/packaging/systemd/"
cp "$here/rust/crates/ov-app/web/assets/logo.png" "$work/source/rust/crates/ov-app/web/assets/"
printf '#!/bin/sh\n' >"$work/source/rust/target/release/openvidia-rs"
printf '#!/bin/sh\npwd >"%s"\n' "$work/cargo-ran-in" >"$work/bin/cargo"
chmod +x "$work/bin/cargo"

for kind in package source; do
  home="$work/home-$kind"
  units="$home/.config/systemd/user"
  unit="$units/openvidia-rs.service"
  run() { env -u XDG_CONFIG_HOME -u OPENVIDIA_BIN_DIR HOME="$home" PATH="$work/bin:$PATH" bash "$work/$kind/install.sh" >"$work/out.txt" 2>&1; }

  check "$kind: a first install succeeds" run
  check "$kind: a first install leaves no backup" test "$(backups)" = 0

  check "$kind: the same unit again succeeds" run
  check "$kind: an unchanged unit is not backed up" test "$(backups)" = 0

  mkdir -p "$unit.d"
  printf '[Service]\nEnvironment=OPENVIDIA_HTTP2=0\n' >"$unit.d/override.conf"
  cp "$unit.d/override.conf" "$work/override.before"
  printf '# edited by hand\n' >>"$unit"
  cp "$unit" "$work/unit.before"
  check "$kind: an upgrade over an edited unit succeeds" run
  check "$kind: the edited unit is kept in one backup" test "$(backups)" = 1
  check "$kind: the backup is the edited unit" sh -c "cmp -s '$work/unit.before' '$units'/openvidia-rs.service.bak-*"
  check "$kind: the new unit is in place" cmp -s "$here/packaging/systemd/openvidia-rs.service" "$unit"
  check "$kind: the screen names the backup" grep -q "openvidia-rs.service.bak-" "$work/out.txt"
  check "$kind: the screen says where changes belong" grep -q "systemctl --user edit openvidia-rs.service" "$work/out.txt"
  check "$kind: the override file is not touched" cmp -s "$work/override.before" "$unit.d/override.conf"
done

check "source: cargo runs where the toolchain is pinned" test "$(cat "$work/cargo-ran-in")" = "$(cd "$work/source/rust" && pwd)"

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "installers: all checks passed"
