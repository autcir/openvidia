#!/usr/bin/env bash
# Switch the user service on port 1919 from the Python proxy to the Rust one.
#   scripts/passa-a-rust.sh --prova     show what would happen, change nothing
#   scripts/passa-a-rust.sh             build, switch, check; roll back to Python on failure
#   scripts/passa-a-rust.sh --indietro  go back to the Python service
set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PORT=1919
BASE="http://localhost:${PORT}"
BIN="$HOME/.local/bin/openvidia-rs"
UNIT_SRC="$ROOT/packaging/systemd/openvidia-rs.service"
UNIT_DST="$HOME/.config/systemd/user/openvidia-rs.service"
TOKEN_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/openvidia/control_token"
MODE="${1:-passa}"

say() { printf '%s\n' "$*"; }
run() { if [ "$MODE" = "--prova" ]; then say "[prova] $*"; else "$@"; fi; }

to_python() {
    systemctl --user stop openvidia-rs.service 2>/dev/null
    systemctl --user disable openvidia-rs.service 2>/dev/null
    systemctl --user enable --now openvidia.service
}

curl_json() { # curl_json PATH [BODY]
    local auth=()
    [ -r "$TOKEN_FILE" ] && auth=(-H "X-OpenVidia-Token: $(tr -d '\n' <"$TOKEN_FILE")")
    if [ $# -gt 1 ]; then
        curl -fsS --max-time 90 "${auth[@]}" -H 'content-type: application/json' -d "$2" "$BASE$1"
    else
        curl -fsS --max-time 10 "${auth[@]}" "$BASE$1"
    fi
}

check_chat() { # check_chat MODEL
    local out
    out=$(curl_json /v1/chat/completions \
        "{\"model\":\"$1\",\"max_tokens\":16,\"messages\":[{\"role\":\"user\",\"content\":\"Say OK\"}]}") || return 1
    printf '%s' "$out" | grep -q '"choices"'
}

verify() {
    curl_json /ops/health >/dev/null || { say "✗ /ops/health failed"; return 1; }
    say "✓ /ops/health"
    for m in openvidia thinkingmachines/inkling-2-small; do
        check_chat "$m" || { say "✗ chat with $m failed"; return 1; }
        say "✓ chat with $m"
    done
}

case "$MODE" in
--indietro)
    say "Back to Python"
    systemctl --user stop openvidia-rs.service
    systemctl --user disable openvidia-rs.service 2>/dev/null
    systemctl --user enable --now openvidia.service
    sleep 2
    if curl_json /health >/dev/null; then
        say "✓ Python answering on :$PORT"
    else
        say "✗ Python not answering"
        exit 1
    fi
    exit 0
    ;;
--prova | passa) ;;
*)
    say "usage: $0 [--prova|--indietro]"
    exit 2
    ;;
esac

say "1. cargo build --release -p ov-app (in $ROOT/rust)"
run bash -c "cd '$ROOT/rust' && CARGO_TARGET_DIR='$ROOT/rust/target' nice -n 19 cargo build --release -p ov-app" || { say "✗ build failed, nothing changed"; exit 1; }
say "2. install binary to $BIN and the unit to $UNIT_DST"
run install -Dm755 "$ROOT/rust/target/release/openvidia-rs" "$BIN" || exit 1
run install -Dm644 "$UNIT_SRC" "$UNIT_DST" || exit 1
run systemctl --user daemon-reload
say "3. stop openvidia.service, start openvidia-rs.service"
# Only one of the two units is enabled, so a reboot never starts both on the same port.
run systemctl --user disable --now openvidia.service
# `enable --now` is a no-op on an already-active unit: the old process would
# keep the deleted inode and the swapped binary would never run. Enable, then restart.
run systemctl --user enable openvidia-rs.service
run systemctl --user restart openvidia-rs.service
if [ "$MODE" = "--prova" ]; then
    say "[prova] wait for /health, then check /ops/health and a chat with openvidia and inkling"
    say "[prova] on any failure: stop openvidia-rs.service and start openvidia.service"
    exit 0
fi

for _ in $(seq 1 30); do
    curl -fsS --max-time 2 "$BASE/health" >/dev/null 2>&1 && break
    sleep 1
done

if verify; then
    say "FINE: Rust is serving on :$PORT (back with: $0 --indietro)"
else
    say "Checks failed: returning to Python"
    to_python
    sleep 2
    if curl_json /health >/dev/null; then
        say "Python restored"
    else
        say "✗ Python did not come back: check 'systemctl --user status openvidia'"
    fi
    exit 1
fi
