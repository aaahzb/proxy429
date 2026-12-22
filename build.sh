#!/usr/bin/env bash
# Build release binaries into release/ with the same version stamp as the Go build.sh
# ("release <tag>" on an exact tag, else "beta <hash>-<HHMM>").
#
# Cross-platform (Windows via Git Bash/MSYS, Linux, macOS):
#   Windows  : default builds the windowless tray app (GUI subsystem + --features tray),
#              matching the Go -H=windowsgui + systray build; --no-tray builds the console variant.
#   Linux/mac  : default builds the headless proxy (`release/proxy429`, console progress/logs);
#              --tray compiles the tray GUI as well (experimental; Linux needs libgtk-3-dev).
#
# Usage: bash build.sh [--tray] [--no-tray]
set -euo pipefail
# Git Bash / MinGit may start without /usr/bin on PATH when launched from PowerShell or cmd.
if [ -d /usr/bin ]; then
  case ":$PATH:" in
    *:/usr/bin:*) ;;
    *) export PATH="/usr/bin:/usr/local/bin:$PATH" ;;
  esac
fi
cd "$(dirname "$0")"

if ! command -v cargo >/dev/null 2>&1; then
  if [ -d "$HOME/.cargo/bin" ]; then export PATH="$HOME/.cargo/bin:$PATH"; fi
fi
if ! command -v cargo >/dev/null 2>&1; then
  echo "error: cargo not found; add ~/.cargo/bin to PATH first" >&2
  exit 1
fi

os_kind=linux
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) os_kind=windows ;;
  Darwin*) os_kind=macos ;;
esac

if [ "$os_kind" = "windows" ]; then tray=1; else tray=0; fi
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

EXE=""
if [ "$os_kind" = "windows" ]; then EXE=".exe"; fi
for b in proxy429 mock429 docgen; do
  cp -f "target/release/$b$EXE" "release/$b$EXE"
done
if [ -f docs/usage.md ]; then
  cp -f docs/usage.md release/usage.md
elif [ -f assets/docs/usage.md ]; then
  cp -f assets/docs/usage.md release/usage.md
fi
[ -f assets/config.example.json ] && cp -f assets/config.example.json release/config.example.json || true

release/docgen$EXE -check

echo "BUILD_OK version=$VERSION platform=$(uname -s)/$(uname -m) -> release/proxy429$EXE"
