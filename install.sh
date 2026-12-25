#!/usr/bin/env bash
# Build and install the Rust OpenVidia binary and, optionally, its user unit.
# Runs as the current user: no root and no global package installation.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
BIN_DIR="${OPENVIDIA_BIN_DIR:-$HOME/.local/bin}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
SERVICE=0

# A unit that differs is copied aside first. Changes made by hand belong in the override file, which
# systemd reads from openvidia-rs.service.d and no installer writes.
install_unit() {
    local new="$1" unit="$UNIT_DIR/openvidia-rs.service" backup
    if [[ -e "$unit" ]] && ! cmp -s "$new" "$unit"; then
        backup="$(mktemp "$unit.bak-$(date +%Y%m%d-%H%M%S)-XXXX")"
        cp -L "$unit" "$backup"
        echo "! the unit already there was different, a copy is in:"
        echo "    $backup"
        echo "  If you had changed it, put your lines in an override that upgrades never touch:"
        echo "    systemctl --user edit openvidia-rs.service"
    fi
    install -m 644 "$new" "$unit"
}

for arg in "$@"; do
    case "$arg" in
        --service) SERVICE=1 ;;
        --help|-h)
            echo 'Usage: ./install.sh [--service]'
            echo '  --service  also enable and restart openvidia-rs.service'
            exit 0 ;;
        *) echo "Unknown argument: $arg" >&2; exit 2 ;;
    esac
done

echo '▶ building openvidia-rs'
# From inside rust/: rustup picks the pinned toolchain by folder, not by manifest path.
(cd "$ROOT/rust" && cargo build --release --locked -p ov-app)

mkdir -p "$BIN_DIR" "$UNIT_DIR" "$ICON_DIR"
install -m 755 "$ROOT/rust/target/release/openvidia-rs" "$BIN_DIR/openvidia-rs"
install_unit "$ROOT/packaging/systemd/openvidia-rs.service"
install -m 644 "$ROOT/rust/crates/ov-app/web/assets/logo.png" "$ICON_DIR/openvidia.png"

echo "✓ binary: $BIN_DIR/openvidia-rs"
echo "✓ unit:   $UNIT_DIR/openvidia-rs.service"
echo "✓ icon:   $ICON_DIR/openvidia.png"

if [[ "$SERVICE" == 1 ]]; then
    systemctl --user daemon-reload
    systemctl --user enable openvidia-rs.service
    # `enable --now` does not restart an active unit after a binary swap.
    systemctl --user restart openvidia-rs.service
    echo "✓ service enabled and restarted"
    systemctl --user --no-pager status openvidia-rs.service || true
else
    echo
    echo "Start it with:"
    echo "  $BIN_DIR/openvidia-rs"
    echo "Enable the user service with:"
    echo "  systemctl --user daemon-reload"
    echo "  systemctl --user enable --now openvidia-rs.service"
fi
