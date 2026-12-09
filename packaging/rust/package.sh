#!/usr/bin/env bash
# Build the Linux x86_64 release tarball, its checksum and nothing else.
# Run from anywhere; output lands in rust/target/package by default.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
VERSION="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/rust/Cargo.toml" | head -1)}"
TARGET="${2:-x86_64-unknown-linux-gnu}"
OUT="${OUT_DIR:-$ROOT/rust/target/package}"

case "$VERSION" in
    ''|*[!0-9A-Za-z._-]*) echo "invalid version: $VERSION" >&2; exit 2 ;;
esac
case "$TARGET" in
    ''|*[!0-9A-Za-z._-]*) echo "invalid target: $TARGET" >&2; exit 2 ;;
esac

NAME="openvidia-rs-${VERSION}-${TARGET}"
STAGE="$OUT/$NAME"

echo "▶ building openvidia-rs $VERSION ($TARGET)"
cargo build --release --locked --manifest-path "$ROOT/rust/Cargo.toml" -p ov-app

rm -rf "$STAGE"
mkdir -p "$STAGE"
install -m 755 "$ROOT/rust/target/release/openvidia-rs" "$STAGE/openvidia-rs"
install -m 755 "$ROOT/packaging/rust/install.sh" "$STAGE/install.sh"
install -m 644 "$ROOT/packaging/rust/README.md" "$STAGE/README.md"
install -m 644 "$ROOT/packaging/systemd/openvidia-rs.service" "$STAGE/openvidia-rs.service"
install -m 644 "$ROOT/docs/rust/ROLLBACK.md" "$STAGE/ROLLBACK.md"
install -m 644 "$ROOT/LICENSE" "$STAGE/LICENSE"
install -m 644 "$ROOT/rust/crates/ov-app/web/assets/logo.png" "$STAGE/logo.png"

tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
(cd "$OUT" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")

echo "✓ $OUT/$NAME.tar.gz"
echo "✓ $OUT/$NAME.tar.gz.sha256"
