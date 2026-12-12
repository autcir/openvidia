#!/usr/bin/env bash
# Build the Windows zip and its checksum, nothing else.
# The binary comes from the Windows release build (runs on Windows, or with
# MinGW-w64 installed on the Linux machine that builds for Windows).
# Run from anywhere; output lands in rust/target/package by default.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/rust/Cargo.toml" | head -1)}"
TARGET="${2:-x86_64-pc-windows-gnu}"
SRC="${SRC_EXE:-$ROOT/rust/target/$TARGET/release/openvidia-rs.exe}"
OUT="${OUT_DIR:-$ROOT/rust/target/package}"

case "$VERSION" in
    ''|*[!0-9A-Za-z._-]*) echo "invalid version" >&2; exit 2 ;;
esac
case "$TARGET" in
    ''|*[!0-9A-Za-z._-]*) echo "invalid target" >&2; exit 2 ;;
esac
if [[ ! -x "$SRC" ]]; then
    echo "missing $SRC : build it first" >&2
    exit 2
fi

NAME="openvidia-rs-${VERSION}-${TARGET}"
STAGE="$OUT/$NAME"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$SRC" "$STAGE/openvidia-rs.exe"
cp "$ROOT/packaging/windows/install.ps1" "$STAGE/install.ps1"
cp "$ROOT/packaging/windows/README-WINDOWS.md" "$STAGE/README-WINDOWS.md"
cp "$ROOT/LICENSE" "$STAGE/LICENSE"

rm -f "$OUT/$NAME.zip"
(cd "$STAGE" && zip -q -X -r "$OUT/$NAME.zip" .)
(cd "$OUT" && sha256sum "$NAME.zip" > "$NAME.zip.sha256")

echo "✓ $OUT/$NAME.zip"
echo "✓ $OUT/$NAME.zip.sha256"