#!/usr/bin/env bash
# Install the teamswarm binary and, optionally, its systemd user unit.
# Runs entirely as the current user: no root, no writes outside $HOME.
#
# Up to 4.x the command was openvidia-rs. It stays as a link to teamswarm, so scripts keep working.
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
BIN_DIR="${OPENVIDIA_BIN_DIR:-$HOME/.local/bin}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"
SERVICE=0

# True when the path is free or holds this program. The header name is in every build of it, so an
# unrelated program that is also called teamswarm is recognised without running it.
is_ours() {
    [[ ! -e "$1" && ! -L "$1" ]] && return 0
    [[ -f "$1" && ! -L "$1" ]] && grep -qa 'x-openvidia-token' "$1"
}

backup_of() {
    local copy
    copy="$(mktemp "$1.bak-$(date +%Y%m%d-%H%M%S)-XXXX")"
    cp -L "$1" "$copy"
    echo "$copy"
}

# A unit that differs is copied aside first. Changes made by hand belong in the override file, which
# systemd reads from teamswarm.service.d and no installer changes.
install_unit() {
    local new="$1" unit="$UNIT_DIR/teamswarm.service"
    if [[ -e "$unit" ]] && ! cmp -s "$new" "$unit"; then
        echo "! the unit already there was different, a copy is in:"
        echo "    $(backup_of "$unit")"
        echo "  If you had changed it, put your lines in an override that upgrades never touch:"
        echo "    systemctl --user edit teamswarm.service"
    fi
    install -m 644 "$new" "$unit"
}

# Replace the unit of 4.x: its overrides move to the new name, the old unit is kept as a backup.
migrate_old_unit() {
    local old="$UNIT_DIR/openvidia-rs.service" file
    [[ -e "$old" ]] || return 0
    if [[ -d "$old.d" ]]; then
        mkdir -p "$UNIT_DIR/teamswarm.service.d"
        for file in "$old.d"/*.conf; do
            [[ -e "$file" && ! -e "$UNIT_DIR/teamswarm.service.d/${file##*/}" ]] || continue
            cp -p "$file" "$UNIT_DIR/teamswarm.service.d/"
        done
    fi
    systemctl --user disable --now openvidia-rs.service
    echo "✓ openvidia-rs.service replaced by teamswarm.service, a copy of the old unit is in:"
    echo "    $(backup_of "$old")"
    rm -f "$old"
}

for arg in "$@"; do
    case "$arg" in
        --service) SERVICE=1 ;;
        --help|-h)
            echo 'Usage: ./install.sh [--service]'
            echo '  --service  also enable and restart teamswarm.service now'
            exit 0 ;;
        *) echo "Unknown argument: $arg" >&2; exit 2 ;;
    esac
done

mkdir -p "$BIN_DIR" "$UNIT_DIR"
unit_file="$(mktemp)"
trap 'rm -f "$unit_file"' EXIT
if is_ours "$BIN_DIR/teamswarm"; then
    command=teamswarm
    install -m 755 "$DIR/teamswarm" "$BIN_DIR/teamswarm"
    ln -sfn teamswarm "$BIN_DIR/openvidia-rs"
    echo "✓ binary: $BIN_DIR/teamswarm (openvidia-rs is a link to it)"
else
    # Another program owns the name here: leave it alone and use the old command.
    command=openvidia-rs
    rm -f "$BIN_DIR/openvidia-rs"
    install -m 755 "$DIR/teamswarm" "$BIN_DIR/openvidia-rs"
    echo "! $BIN_DIR/teamswarm is another program and was not touched"
    echo "✓ binary: $BIN_DIR/openvidia-rs (use this name for the command)"
fi
sed "s|^ExecStart=.*|ExecStart=\"$BIN_DIR/$command\" foreground|" "$DIR/teamswarm.service" >"$unit_file"
# The default folder keeps the unit as shipped, with systemd's own name for the home.
if [[ "$BIN_DIR" == "$HOME/.local/bin" ]]; then
    sed "s|^ExecStart=.*|ExecStart=%h/.local/bin/$command foreground|" "$DIR/teamswarm.service" >"$unit_file"
fi
install_unit "$unit_file"
echo "✓ unit:   $UNIT_DIR/teamswarm.service"

if [[ -f "$DIR/logo.png" ]]; then
    mkdir -p "$ICON_DIR"
    install -m 644 "$DIR/logo.png" "$ICON_DIR/teamswarm.png"
    echo "✓ icon:   $ICON_DIR/teamswarm.png"
fi

if [[ "$SERVICE" == 1 ]]; then
    migrate_old_unit
    systemctl --user daemon-reload
    systemctl --user enable teamswarm.service
    # `enable --now` is a no-op on an already-active unit, so an upgrade would
    # keep the replaced binary's old inode. Restart starts it on a fresh install.
    systemctl --user restart teamswarm.service
    echo "✓ service enabled and restarted"
    systemctl --user --no-pager status teamswarm.service || true
else
    echo
    echo "Start it with:"
    echo "  $BIN_DIR/$command"
    if [[ -e "$UNIT_DIR/openvidia-rs.service" ]]; then
        echo "openvidia-rs.service is still there and keeps working. To move to the new unit:"
        echo "  run this installer again with --service"
    else
        echo "Enable the user service with:"
        echo "  systemctl --user daemon-reload"
        echo "  systemctl --user enable --now teamswarm.service"
    fi
fi
