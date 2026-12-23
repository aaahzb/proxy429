#!/usr/bin/env bash
# macOS-only E2E: launch release/Proxy429.app/Contents/MacOS/proxy429 WITH the menu-bar tray enabled
# (no -no-tray) and prove it initializes the AppKit status item on the main thread and serves the
# console. If tray creation fails on main thread, run_tray_loop returns early and run_from_args shuts
# down the server, so staying alive and answering HTTP after 5s is a behavioral assertion on the tray.
set -eu
export PATH="/usr/bin:/usr/local/bin:$PATH"
case "$(uname -s)" in Darwin*) ;; *) echo "SKIP: tray-launch-macos is macOS-only"; exit 0 ;; esac

cd "$(dirname "$0")/../.."
BIN="release/Proxy429.app/Contents/MacOS/proxy429"
[ -x "$BIN" ] || { echo "ABORT: run bash build.sh (tray build) first; missing $BIN" >&2; exit 1; }

OUT=$(mktemp -d "${TMPDIR:-/tmp}/proxy429-tray-test.XXXXXX")
CFG="$OUT/config.json"
PID=""
cleanup() {
  if [ -n "$PID" ]; then
    kill "$PID" 2>/dev/null || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
      kill -0 "$PID" 2>/dev/null || break
      sleep 0.2
    done
    kill -9 "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
  fi
  rm -rf "$OUT"
}
trap cleanup EXIT

python3 - "$CFG" <<'PY'
import json, sys, pathlib
cfg = json.loads(pathlib.Path("test/smoke/config.json").read_text(encoding="utf-8"))
cfg["listen"] = "127.0.0.1:18093"
cfg["responses_listen"] = "127.0.0.1:18094"
pathlib.Path(sys.argv[1]).write_text(json.dumps(cfg), encoding="utf-8")
PY

"$BIN" -config "$CFG" >"$OUT/proxy.log" 2>&1 &
PID=$!

up=0
i=0
while [ "$i" -lt 40 ]; do
  i=$((i + 1))
  if ! kill -0 "$PID" 2>/dev/null; then
    echo "FAIL: tray-enabled proxy exited before listening" >&2
    cat "$OUT/proxy.log" >&2
    exit 1
  fi
  if curl -fsS --max-time 2 "http://127.0.0.1:18093/__logs/data" >"$OUT/data.json" 2>/dev/null; then
    up=1
    break
  fi
  sleep 0.5
done
[ "$up" -eq 1 ] || { echo "FAIL: console never came up in tray mode" >&2; cat "$OUT/proxy.log" >&2; exit 1; }

sleep 5
kill -0 "$PID" 2>/dev/null || { echo "FAIL: tray-enabled proxy exited during 5s tray loop run" >&2; cat "$OUT/proxy.log" >&2; exit 1; }
curl -fsS --max-time 5 "http://127.0.0.1:18093/__logs/data" >"$OUT/data2.json"
grep -q '"version"' "$OUT/data2.json" || { echo "FAIL: /__logs/data missing version field" >&2; exit 1; }
if grep -q '\[tray\] failed' "$OUT/data2.json" "$OUT/proxy.log"; then
  echo "FAIL: tray error logged while running" >&2
  grep '\[tray\]' "$OUT/proxy.log" >&2 || true
  exit 1
fi

echo "MACOS TRAY LAUNCH PASS (proxy alive in menu-bar tray mode and serving /__logs/data)"
