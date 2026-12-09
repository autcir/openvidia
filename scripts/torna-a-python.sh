#!/usr/bin/env bash
# Switch the user service on :1919 back to the archived Python front end.
#   scripts/torna-a-python.sh --prova     show the planned commands, change nothing
#   scripts/torna-a-python.sh             stop Rust, start the archive, verify health
#   scripts/torna-a-python.sh --rust      stop the archive process and restore Rust
#
# The archive lives in a separate worktree and shares the same
# ~/.config/openvidia directory. Nothing here edits that directory or deletes
# the archive. Only the PID recorded by this script is stopped, never a pattern.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PORT="${OPENVIDIA_PORT:-1919}"
BASE="http://localhost:${PORT}"
ARCHIVE_TAG="python-final"
WORKTREE="${OPENVIDIA_PYTHON_WORKTREE:-$HOME/.local/share/openvidia-python}"
STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/openvidia"
PID_FILE="$STATE_DIR/python-rollback.pid"
LOG_FILE="$STATE_DIR/python-rollback.log"
MODE="${1:-passa}"

say() { printf '%s\n' "$*"; }
run() { if [ "$MODE" = "--prova" ]; then say "[prova] $*"; else "$@"; fi; }

health() {
    curl -fsS --max-time 3 "$BASE/health" >/dev/null 2>&1
}

wait_health() {
    for _ in $(seq 1 40); do
        health && return 0
        sleep 1
    done
    return 1
}

restore_rust() {
    systemctl --user enable openvidia-rs.service
    systemctl --user restart openvidia-rs.service
    if wait_health; then
        say "✓ Rust restored on :$PORT"
    else
        say "✗ Rust did not answer on :$PORT"
        return 1
    fi
}

case "$MODE" in
--prova | passa | --rust) ;;
*)
    say "usage: $0 [--prova|--rust]"
    exit 2
    ;;
esac

if [ "$MODE" = "--rust" ]; then
    say "Restoring the Rust service"
    if [ -f "$PID_FILE" ]; then
        PID="$(cat "$PID_FILE")"
        if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
            run kill -TERM "$PID"
        fi
        run rm -f "$PID_FILE"
    fi
    say "1. stop any Python unit"
    run systemctl --user disable --now openvidia.service 2>/dev/null || true
    say "2. enable and restart openvidia-rs"
    if [ "$MODE" = "--prova" ]; then
        say "[prova] systemctl --user enable openvidia-rs.service"
        say "[prova] systemctl --user restart openvidia-rs.service"
        exit 0
    fi
    restore_rust
    exit $?
fi

git -C "$ROOT" rev-parse --verify "refs/tags/$ARCHIVE_TAG" >/dev/null 2>&1 \
    || { say "✗ tag $ARCHIVE_TAG is missing; fetch tags first"; exit 1; }

say "1. check out the archive at $WORKTREE"
if [ ! -e "$WORKTREE/.git" ]; then
    run git -C "$ROOT" worktree add "$WORKTREE" "$ARCHIVE_TAG"
else
    say "✓ archive already at $WORKTREE"
fi
say "2. stop the Rust unit"
run systemctl --user disable --now openvidia-rs.service
say "3. start Python in the background and record its PID"
if [ "$MODE" = "--prova" ]; then
    say "[prova] mkdir -p $STATE_DIR"
    say "[prova] cd $WORKTREE && uv sync --frozen --no-dev --quiet"
    say "[prova] cd $WORKTREE && nohup uv run openvidia foreground > $LOG_FILE 2>&1 & echo \$! > $PID_FILE"
    say "[prova] wait for $BASE/health, then restore Rust on failure"
    exit 0
fi

mkdir -p "$STATE_DIR"
bash -c "cd '$WORKTREE' && uv sync --frozen --no-dev --quiet"
bash -c "cd '$WORKTREE' && nohup uv run openvidia foreground > '$LOG_FILE' 2>&1 & echo \$! > '$PID_FILE'"
if wait_health; then
    say "✓ Python answering on :$PORT (pid $(cat "$PID_FILE"))"
    say "  back to Rust: scripts/torna-a-python.sh --rust"
else
    say "✗ Python did not start; see $LOG_FILE"
    PID="$(cat "$PID_FILE" 2>/dev/null || true)"
    [ -n "$PID" ] && kill -TERM "$PID" 2>/dev/null || true
    restore_rust
    exit 1
fi
