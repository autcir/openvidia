#!/usr/bin/env bash
# Build TeamSwarm from source and install it. Runs as the current user: no root and no global
# package installation. The installing itself is packaging/rust/install.sh, the one in the releases.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"

for arg in "$@"; do
    case "$arg" in
        --service) ;;
        --help|-h) exec bash "$ROOT/packaging/rust/install.sh" --help ;;
        *) echo "Unknown argument: $arg" >&2; exit 2 ;;
    esac
done

echo '▶ building teamswarm'
# From inside rust/: rustup picks the pinned toolchain by folder, not by manifest path.
(cd "$ROOT/rust" && cargo build --release --locked -p ov-app)

package="$(mktemp -d)"
trap 'rm -rf "$package"' EXIT
cp "$ROOT/rust/target/release/teamswarm" "$ROOT/packaging/systemd/teamswarm.service" \
    "$ROOT/packaging/rust/install.sh" "$ROOT/rust/crates/ov-app/web/assets/logo.png" "$package/"
bash "$package/install.sh" "$@"
