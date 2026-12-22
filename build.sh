#!/usr/bin/env bash
# Build release binaries into release/ with version stamp matching Go build.sh conventions.
# Windows release matches the Go build (-H=windowsgui + systray): tray app without a console window.
# Usage: bash build.sh [--tray] [--no-tray]
set -euo pipefail
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
  if [ -d "$HOME/.cargo/bin" ]; then export PATH="$HOME/.cargo/bin:$PATH"; fi
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found; add ~/.cargo/bin to PATH first" >&2
  exit 1
fi

tray=1
for arg in "$@"; do
  case "$arg" in
    --tray) tray=1 ;;
    --no-tray) tray=0 ;;
    *) echo "error: unknown argument $arg" >&2; exit 1 ;;
  esac
done

if TAG=$(git describe --exact-match --tags HEAD 2>/dev/null); then
  VERSION="release $TAG"
else
  HASH=$(git rev-parse --short HEAD 2>/dev/null || echo dev)
  VERSION="beta $HASH-$(date +%H%M)"
fi

export PROXY429_VERSION="$VERSION"
mkdir -p release

if [ "$tray" -eq 1 ]; then
  export P429_GUI_SUBSYSTEM=1
  cargo build --release --locked -p p429-proxy --bin proxy429 --features tray
else
  export P429_GUI_SUBSYSTEM=0
  cargo build --release --locked -p p429-proxy --bin proxy429
fi
cargo build --release --locked -p p429-mock429 --bin mock429
cargo build --release --locked -p p429-docgen --bin docgen

cp -f target/release/proxy429.exe release/proxy429.exe 2>/dev/null || cp -f target/release/proxy429 release/proxy429
cp -f target/release/mock429.exe release/mock429.exe 2>/dev/null || cp -f target/release/mock429 release/mock429
cp -f target/release/docgen.exe release/docgen.exe 2>/dev/null || cp -f target/release/docgen release/docgen
[ -f docs/usage.md ] && cp -f docs/usage.md release/usage.md || true
[ -f assets/config.example.json ] && cp -f assets/config.example.json release/config.example.json || true

if [ -x release/docgen.exe ]; then
  ./release/docgen.exe -check
fi

echo "BUILD_OK version=$VERSION platform=windows/x86_64 -> release/proxy429.exe"
