#!/usr/bin/env bash
# Build release binaries into release/ with version stamp:
#   "release <tag>" when HEAD is exactly a v* tag, otherwise "beta <git short hash>-<HHMM>".
#
# Cross-platform (Windows via Git Bash/MSYS, Linux, macOS):
#   Windows : default builds the windowless tray app (GUI subsystem + --features tray);
#             --no-tray builds the console-subsystem variant.
#   macOS   : default builds the menu-bar tray app release/Proxy429.app (LSUIElement, ad-hoc signed);
#             --no-tray builds a headless bare binary release/proxy429.
#   Linux   : headless binary release/proxy429 (no tray GUI).
#
# Honors CARGO_TARGET_DIR (useful when the checkout lives in a file-synced folder).
# Usage: bash build.sh [--no-tray] [--tray]
set -euo pipefail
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

if [ "$os_kind" = "linux" ]; then tray=0; else tray=1; fi
for arg in "$@"; do
  case "$arg" in
    --tray) tray=1 ;;
    --no-tray) tray=0 ;;
    *) echo "error: unknown argument $arg" >&2; exit 1 ;;
  esac
done

if [ "$os_kind" = "linux" ] && [ "$tray" -eq 1 ]; then
  echo "error: Linux builds are headless (no tray GUI is bundled); omit --tray" >&2
  exit 1
fi

if [ -z "${CARGO_TARGET_DIR:-}" ]; then
  TARGET_DIR="$PWD/target"
elif command -v cygpath >/dev/null 2>&1; then
  TARGET_WIN="$(cygpath -w "$CARGO_TARGET_DIR")"
  TARGET_DIR="$(cygpath -u "$TARGET_WIN")"
  export CARGO_TARGET_DIR="$TARGET_WIN"
elif [ "$os_kind" = "windows" ]; then
  case "$CARGO_TARGET_DIR" in
    [A-Za-z]:*)
      d=$(printf '%s' "${CARGO_TARGET_DIR%%:*}" | tr 'A-Z' 'a-z')
      r=${CARGO_TARGET_DIR#*:}
      r=$(printf '%s' "$r" | tr '\134' '/')
      TARGET_DIR="/$d$r"
      export CARGO_TARGET_DIR="$d:$r"
      ;;
    /[A-Za-z]/*)
      d=$(printf '%s' "$CARGO_TARGET_DIR" | cut -c 2)
      r=${CARGO_TARGET_DIR#??}
      TARGET_DIR="/$d$r"
      export CARGO_TARGET_DIR="$(printf '%s' "$d" | tr 'a-z' 'A-Z'):$r"
      ;;
    *)
      TARGET_DIR="$CARGO_TARGET_DIR"
      ;;
  esac
else
  TARGET_DIR="$CARGO_TARGET_DIR"
fi
mkdir -p "$TARGET_DIR" release

if TAG=$(git describe --exact-match --tags --match 'v*' HEAD 2>/dev/null); then
  VERSION="release $TAG"
else
  HASH=$(git rev-parse --short HEAD 2>/dev/null || echo dev)
  VERSION="beta $HASH-$(date +%H%M)"
fi

export PROXY429_VERSION="$VERSION"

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
for b in mock429 docgen; do
  cp -f "$TARGET_DIR/release/$b$EXE" "release/$b$EXE"
done
cp -f docs/usage.md release/usage.md
cp -f assets/config.example.json release/config.example.json

check_version() {
  local bin="$1"
  local out
  out="$("$bin" --version)" || { echo "error: $bin --version failed" >&2; exit 1; }
  if [ "$out" != "proxy429 $VERSION" ]; then
    echo "error: version mismatch from $bin: got [$out], want [proxy429 $VERSION]" >&2
    exit 1
  fi
}

case "$os_kind" in
  macos)
    if [ "$tray" -eq 1 ]; then
      APP="release/Proxy429.app"
      rm -rf "$APP"
      mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
      cp -f "$TARGET_DIR/release/proxy429" "$APP/Contents/MacOS/proxy429"
      cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Proxy429</string>
  <key>CFBundleDisplayName</key><string>Proxy429</string>
  <key>CFBundleIdentifier</key><string>com.proxy429.app</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>proxy429</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
      rm -f release/proxy429
      if codesign -s - --force --deep "$APP" >/dev/null 2>&1; then
        echo "ad-hoc signed (first launch needs Privacy & Security -> Open Anyway)"
      else
        echo "unsigned (codesign unavailable; run manually: codesign -s - --force $APP)"
      fi
      check_version "$APP/Contents/MacOS/proxy429"
      release/docgen -check
      echo "BUILD_OK version=$VERSION platform=darwin -> $APP"
    else
      cp -f "$TARGET_DIR/release/proxy429" release/proxy429
      check_version release/proxy429
      release/docgen -check
      echo "BUILD_OK version=$VERSION platform=darwin (headless) -> release/proxy429"
    fi
    ;;
  windows)
    cp -f "$TARGET_DIR/release/proxy429.exe" release/proxy429.exe
    check_version release/proxy429.exe
    release/docgen.exe -check
    echo "BUILD_OK version=$VERSION platform=windows -> release/proxy429.exe"
    ;;
  linux)
    cp -f "$TARGET_DIR/release/proxy429" release/proxy429
    check_version release/proxy429
    release/docgen -check
    echo "BUILD_OK version=$VERSION platform=linux -> release/proxy429"
    ;;
esac
