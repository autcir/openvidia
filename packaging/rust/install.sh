#!/usr/bin/env bash
# Install the openvidia-rs binary and, optionally, its systemd user unit.
# Runs entirely as the current user: no root, no writes outside $HOME.
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
BIN_DIR="${OPENVIDIA_BIN_DIR:-$HOME/.local/bin}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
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
            echo '  --service  also enable and start openvidia-rs.service now'
            exit 0 ;;
        *) echo "Unknown argument: $arg" >&2; exit 2 ;;
    esac
done

mkdir -p "$BIN_DIR" "$UNIT_DIR"
install -m 755 "$DIR/openvidia-rs" "$BIN_DIR/openvidia-rs"
install_unit "$DIR/openvidia-rs.service"

echo "✓ binary: $BIN_DIR/openvidia-rs"
echo "✓ unit:   $UNIT_DIR/openvidia-rs.service"

if [[ "$SERVICE" == 1 ]]; then
    systemctl --user daemon-reload
    systemctl --user enable openvidia-rs.service
    # `enable --now` is a no-op on an already-active unit, so an upgrade would
    # keep the replaced binary's old inode. Restart starts it on a fresh install.
    systemctl --user restart openvidia-rs.service
    echo "✓ service enabled and restarted"
    systemctl --user --no-pager status openvidia-rs.service || true
else
    echo
    echo "Enable the user service with:"
    echo "  systemctl --user daemon-reload"
    echo "  systemctl --user enable --now openvidia-rs.service"
fi
