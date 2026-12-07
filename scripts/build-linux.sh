#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

MISSING=0
if ! pkg-config --exists gtk+-3.0 2>/dev/null; then
  MISSING=1
fi
if ! pkg-config --exists ayatana-appindicator3-0.1 2>/dev/null && ! pkg-config --exists appindicator3-0.1 2>/dev/null; then
  MISSING=1
fi

if [[ "$MISSING" -ne 0 ]]; then
  echo "Missing Linux system dependencies. On Debian/Ubuntu, install them with:" >&2
  echo "  sudo apt-get update && sudo apt-get install -y pkg-config libgtk-3-dev libayatana-appindicator3-dev libxdo-dev libxkbcommon-dev libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev" >&2
  exit 1
fi

BUILD_DEB=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --deb)
      BUILD_DEB=1
      shift
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

cargo build --release

mkdir -p "$ROOT_DIR/dist"
cp "$ROOT_DIR/target/release/grade-menu" "$ROOT_DIR/dist/grade-menu"
chmod +x "$ROOT_DIR/dist/grade-menu"

echo "Built: $ROOT_DIR/dist/grade-menu"

if [[ "$BUILD_DEB" -eq 1 ]] || cargo deb --version >/dev/null 2>&1; then
  if ! cargo deb --version >/dev/null 2>&1; then
    echo "cargo-deb not found. Install it with: cargo install cargo-deb" >&2
    exit 1
  fi
  cargo deb --no-build --output "$ROOT_DIR/dist/grade-menu-linux-x86_64.deb"
  echo "Built DEB: $ROOT_DIR/dist/grade-menu-linux-x86_64.deb"
fi
