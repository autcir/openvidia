#!/usr/bin/env bash
# Installs the Squadra plugin into Antigravity: copies plugins/squadra to <config>/plugins/openvidia-squadra.
# It replaces only a previous copy of this same plugin, and never touches anything else.
# Test files are not installed. Usage: plugins/install-antigravity.sh [--uninstall]
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="$HERE/squadra"
CONFIG="${ANTIGRAVITY_CONFIG_DIR:-$HOME/.gemini/config}"
DST="$CONFIG/plugins/openvidia-squadra"

is_ours() { [ -f "$1/plugin.json" ] && grep -q '"name": "openvidia-squadra"' "$1/plugin.json"; }

if [ "${1:-}" = "--uninstall" ]; then
  if [ -d "$DST" ] && is_ours "$DST"; then rm -r -- "$DST"; echo "removed $DST"; else echo "nothing to remove at $DST"; fi
  exit 0
fi

[ -f "$SRC/plugin.json" ] || { echo "plugin source not found: $SRC" >&2; exit 1; }
command -v node >/dev/null || { echo "node is required by the side panel" >&2; exit 1; }
if [ -e "$DST" ] && ! is_ours "$DST"; then
  echo "refusing to overwrite $DST: it is not this plugin" >&2
  exit 1
fi

mkdir -p "$CONFIG/plugins"
if [ -d "$DST" ]; then rm -r -- "$DST"; fi
mkdir -p "$DST"
tar -C "$SRC" --exclude='./sidecars/squadra_board/test' -cf - . | tar -C "$DST" -xf -
echo "installed $DST"
echo "Turn it on from Antigravity's Customizations page if it is not already on (plugins are enabled by default)."
