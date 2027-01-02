#!/bin/sh
# Tests what the two installers do to a systemd unit that is already there. Everything runs in a
# temporary home, with a fake cargo, a fake binary and a fake systemctl that only writes down its calls.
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
backups() { find "$units" -maxdepth 1 -name 'teamswarm.service.bak-*' | wc -l | tr -d ' '; }

# The release package: installer, binary and unit in one folder.
mkdir -p "$work/package" "$work/bin"
cp "$here/packaging/rust/install.sh" "$here/packaging/systemd/teamswarm.service" "$work/package/"
# The installers know their own program by this header name, which every build contains.
printf '#!/bin/sh\n# x-openvidia-token\necho new\n' >"$work/package/teamswarm"

# The source tree: the same layout as the repository, with a cargo that builds nothing.
mkdir -p "$work/source/packaging/systemd" "$work/source/packaging/rust" "$work/source/rust/target/release" "$work/source/rust/crates/ov-app/web/assets"
cp "$here/install.sh" "$work/source/"
cp "$here/packaging/rust/install.sh" "$work/source/packaging/rust/"
cp "$here/packaging/systemd/teamswarm.service" "$work/source/packaging/systemd/"
cp "$here/rust/crates/ov-app/web/assets/logo.png" "$work/source/rust/crates/ov-app/web/assets/"
cp "$work/package/teamswarm" "$work/source/rust/target/release/teamswarm"
printf '#!/bin/sh\npwd >"%s"\n' "$work/cargo-ran-in" >"$work/bin/cargo"
printf '#!/bin/sh\necho "$*" >>"%s"\n' "$work/systemctl-calls" >"$work/bin/systemctl"
chmod +x "$work/bin/cargo" "$work/bin/systemctl"

for kind in package source; do
  home="$work/home-$kind"
  units="$home/.config/systemd/user"
  unit="$units/teamswarm.service"
  run() { env -u XDG_CONFIG_HOME -u OPENVIDIA_BIN_DIR HOME="$home" PATH="$work/bin:$PATH" bash "$work/$kind/install.sh" "$@" >"$work/out.txt" 2>&1; }

  check "$kind: a first install succeeds" run
  check "$kind: a first install leaves no backup" test "$(backups)" = 0
  check "$kind: the command runs" test "$("$home/.local/bin/teamswarm")" = new
  check "$kind: the old command is a link to it" test "$(readlink "$home/.local/bin/openvidia-rs")" = teamswarm
  check "$kind: no service is touched without --service" test ! -e "$work/systemctl-calls"

  check "$kind: the same unit again succeeds" run
  check "$kind: an unchanged unit is not backed up" test "$(backups)" = 0

  mkdir -p "$unit.d"
  printf '[Service]\nEnvironment=OPENVIDIA_HTTP2=0\n' >"$unit.d/override.conf"
  cp "$unit.d/override.conf" "$work/override.before"
  printf '# edited by hand\n' >>"$unit"
  cp "$unit" "$work/unit.before"
  check "$kind: an upgrade over an edited unit succeeds" run
  check "$kind: the edited unit is kept in one backup" test "$(backups)" = 1
  check "$kind: the backup is the edited unit" sh -c "cmp -s '$work/unit.before' '$units'/teamswarm.service.bak-*"
  check "$kind: the new unit is in place" cmp -s "$here/packaging/systemd/teamswarm.service" "$unit"
  check "$kind: the screen names the backup" grep -q "teamswarm.service.bak-" "$work/out.txt"
  check "$kind: the screen says where changes belong" grep -q "systemctl --user edit teamswarm.service" "$work/out.txt"
  check "$kind: the override file is not touched" cmp -s "$work/override.before" "$unit.d/override.conf"

  # An installation of 4.x: a real openvidia-rs file, its unit and its override.
  home="$work/old-$kind"
  units="$home/.config/systemd/user"
  mkdir -p "$home/.local/bin" "$units/openvidia-rs.service.d"
  printf '#!/bin/sh\necho old\n' >"$home/.local/bin/openvidia-rs"
  chmod +x "$home/.local/bin/openvidia-rs"
  printf '[Service]\nExecStart=%%h/.local/bin/openvidia-rs foreground\n' >"$units/openvidia-rs.service"
  cp "$work/override.before" "$units/openvidia-rs.service.d/override.conf"
  check "$kind: an upgrade from 4.x succeeds" run
  check "$kind: the old command runs the new program" test "$("$home/.local/bin/openvidia-rs")" = new
  check "$kind: the old unit stays without --service" test -e "$units/openvidia-rs.service"
  check "$kind: the screen says how to move" grep -q "openvidia-rs.service is still there" "$work/out.txt"
  check "$kind: an upgrade from 4.x with --service succeeds" run --service
  check "$kind: the old unit is gone" test ! -e "$units/openvidia-rs.service"
  check "$kind: the old unit is kept as a backup" sh -c "ls '$units'/openvidia-rs.service.bak-* >/dev/null"
  check "$kind: the old override moved" cmp -s "$work/override.before" "$units/teamswarm.service.d/override.conf"
  check "$kind: the old service is stopped" grep -q "disable --now openvidia-rs.service" "$work/systemctl-calls"
  check "$kind: the new service is started" grep -q "restart teamswarm.service" "$work/systemctl-calls"
  rm "$work/systemctl-calls"

  # Another program already owns the name teamswarm.
  home="$work/taken-$kind"
  units="$home/.config/systemd/user"
  mkdir -p "$home/.local/bin"
  printf '#!/bin/sh\necho other\n' >"$work/other-$kind"
  chmod +x "$work/other-$kind"
  ln -s "$work/other-$kind" "$home/.local/bin/teamswarm"
  check "$kind: an install next to another teamswarm succeeds" run
  check "$kind: the other program is not touched" test "$("$home/.local/bin/teamswarm")" = other
  check "$kind: the old command is installed" test "$("$home/.local/bin/openvidia-rs")" = new
  check "$kind: the unit starts the old command" grep -qx "ExecStart=%h/.local/bin/openvidia-rs foreground" "$units/teamswarm.service"
  check "$kind: the same install again succeeds" run
  check "$kind: the other program is still not touched" test "$("$home/.local/bin/teamswarm")" = other
done

check "source: cargo runs where the toolchain is pinned" test "$(cat "$work/cargo-ran-in")" = "$(cd "$work/source/rust" && pwd)"

if [ "$failures" -ne 0 ]; then
  echo "$failures check(s) failed"
  exit 1
fi
echo "installers: all checks passed"
