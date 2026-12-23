#!/usr/bin/env bash
# Real-binary proxycheck watchdog E2E (Windows-only) against the built release/proxy429.exe + release/mock429.exe.
# Run A = ARMED path: fake reg.bat earlier in PATH (per-process only, no system change) reports
#         ProxyEnable=1 + ProxyServer set, NO_PROXY/ProxyOverride missing; env NO_PROXY stripped.
#         The trap must surface as a Status-tab note (proxyNote span bound to hijackRisk, no red
#         banner id), and POST /__hijackdismiss must clear the field for this run without writing
#         anything to disk.
# Run B = QUIET path: real registry, env NO_PROXY stripped -> watchdog stays quiet when user-env
#         NO_PROXY covers loopback (or no system proxy is on).
set -u
export PATH="/usr/bin:/usr/local/bin:$PATH"
if ! command -v sleep >/dev/null 2>&1; then
  sleep() { ping -n 2 127.0.0.1 >/dev/null 2>&1; }
fi
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) ;; *) echo "SKIP: exe-watchdog is Windows-only (proxycheck reads the registry)"; exit 0;; esac
cd "$(dirname "$0")/../.."

MOCK_SRC="release/mock429.exe"
EXE="release/proxy429.exe"
[ -f "$MOCK_SRC" ] && [ -f "$EXE" ] || { echo "ABORT: run bash build.sh first (need release/proxy429.exe and release/mock429.exe)"; exit 1; }

# Scratch dir outside the checkout: program-level files land next to the staged config and
# never dirty a synced working tree.
OUT=$(mktemp -d)
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) command -v cygpath >/dev/null 2>&1 && OUT=$(cygpath -m "$OUT") ;; esac
CFG="$OUT/exe-cfg.json"
cp test/smoke/config.json "$CFG" || { echo "ABORT: cannot stage config.json"; exit 1; }
MOCK="$OUT/mock.exe"
cp "$MOCK_SRC" "$MOCK" || { echo "ABORT: cannot stage mock429"; exit 1; }
FAKE=$(mktemp -d)

MOCK_PID=""
PROXY_PID=""
cleanup() {
  for pid in $MOCK_PID $PROXY_PID; do [ -n "$pid" ] && kill "$pid" 2>/dev/null; done
  for p in 9099 18083 18084; do
    pid=$(netstat -ano 2>/dev/null | grep -E ":$p .*LISTENING" | awk '{print $NF}' | head -1)
    [ -n "$pid" ] && taskkill //F //PID "$pid" >/dev/null 2>&1
  done
  wait 2>/dev/null
  rm -rf "$FAKE" "$OUT"
  true
}
trap cleanup EXIT

{ for l in '@echo off' \
  'if "%~4"=="ProxyEnable" goto pe' \
  'if "%~4"=="ProxyServer" goto ps' \
  'exit /b 1' \
  ':pe' \
  'echo.' \
  'echo HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Internet Settings' \
  'echo     ProxyEnable    REG_DWORD    0x1' \
  'exit /b 0' \
  ':ps' \
  'echo.' \
  'echo HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Internet Settings' \
  'echo     ProxyServer    REG_SZ    10.10.1.105:8118' \
  'exit /b 0'; do printf '%s\r\n' "$l"; done; } > "$FAKE/reg.bat"

fail=0
ck() { if [ "$1" = "$2" ]; then echo "PASS: $3"; else echo "FAIL: $3 (got [$1] want [$2])"; fail=1; fi; }

probe() { curl -s -o /dev/null --max-time 1 "http://127.0.0.1:$1$2"; }
for p in 9099 18083 18084; do
  probe "$p" / && { echo "ABORT: $p busy"; exit 1; }
done

"$MOCK" >"$OUT/mock.log" 2>&1 &
MOCK_PID=$!

wait_ports() {
  i=0
  while [ "$i" -lt 40 ]; do
    i=$((i + 1))
    if probe 18083 /__logs && probe 18084 /; then return 0; fi
    sleep 0.5
  done
  return 1
}
kill_proxy() {
  for p in 18083 18084; do
    local wpid; wpid=$(netstat -ano 2>/dev/null | grep ":$p " | grep LISTENING | awk '{print $NF}' | head -1)
    [ -n "$wpid" ] && taskkill //F //PID "$wpid" >/dev/null 2>&1
  done
  if [ -n "$PROXY_PID" ]; then
    taskkill //F //PID "$PROXY_PID" >/dev/null 2>&1
    kill "$PROXY_PID" 2>/dev/null
    wait "$PROXY_PID" 2>/dev/null
  fi
  PROXY_PID=""
  sleep 0.5
  return 0
}

echo "=== Run A: armed path (fake reg + env NO_PROXY stripped) ==="
( PATH="$FAKE:$PATH"; unset NO_PROXY no_proxy; exec "$EXE" -config "$CFG" -no-tray ) >"$OUT/exe-a.log" 2>&1 &
PROXY_PID=$!
wait_ports || { echo "ABORT: ports never up (A)"; cat "$OUT/exe-a.log"; exit 1; }
sleep 1
curl -s --max-time 10 http://127.0.0.1:18083/__logs/data > "$OUT/data-a.json"
code1=$(curl -s -o /dev/null -w "%{http_code}" --max-time 30 -X POST http://127.0.0.1:18083/v1/messages -H "Content-Type: application/json" -d '{"model":"smoke","max_tokens":32,"stream":true,"messages":[{"role":"user","content":"hi"}]}')
code2=$(curl -s -o /dev/null -w "%{http_code}" --max-time 30 -X POST http://127.0.0.1:18084/v1/responses -H "Content-Type: application/json" -d '{"model":"gpt-5-codex","stream":true,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}]}')
curl -s --max-time 10 http://127.0.0.1:18083/__logs > "$OUT/page-a.html"
if TAG=$(git describe --exact-match --tags --match 'v*' HEAD 2>/dev/null); then
  vexp='"version":"release '"$TAG"
else
  vexp='"version":"beta '"$(git rev-parse --short HEAD)"'-'
fi
if grep -q "$vexp" "$OUT/data-a.json"; then v=1; else v=0; fi
ck "$v" "1" "version stamp matches HEAD build"
ck "$code1" "200" "anthropic port proxies"
ck "$code2" "200" "responses port proxies"
ck "$(grep -o '"hijackRisk":true' "$OUT/data-a.json" | head -1)" '"hijackRisk":true' "hijackRisk armed in /__logs/data"
ck "$(grep -o '"hijackDetail":"10\.10\.1\.105:8118"' "$OUT/data-a.json" | head -1)" '"hijackDetail":"10.10.1.105:8118"' "hijackDetail carries the proxy address"
ck "$(grep -o '\[proxycheck\] system proxy is on' "$OUT/data-a.json" | wc -l)" "1" "armed transition log line"
ck "$(grep -o '10\.10\.1\.105:8118' "$OUT/data-a.json" | head -1)" "10.10.1.105:8118" "log line carries proxy address"
pn=$(grep -c 'id="proxyNote"' "$OUT/page-a.html"); [ "$pn" -ge 1 ] && pn=1
ck "$pn" "1" "status note span present in page"
js=$(grep -c 'd\.hijackRisk' "$OUT/page-a.html"); [ "$js" -ge 1 ] && js=1
ck "$js" "1" "poll JS binds the note to hijackRisk"
ck "$(grep -c 'id="hijackWarn"' "$OUT/page-a.html")" "0" "old red banner id is gone"
dismiss=$(curl -s --max-time 10 -X POST http://127.0.0.1:18083/__hijackdismiss)
ck "$(printf '%s' "$dismiss" | grep -o '"ok":true' | head -1)" '"ok":true' "dismiss endpoint accepts"
curl -s --max-time 10 http://127.0.0.1:18083/__logs/data > "$OUT/data-a2.json"
ck "$(grep -c '"hijackRisk"' "$OUT/data-a2.json")" "0" "hijackRisk cleared after dismiss (this run)"
ck "$(ls "$OUT" | grep -c 'program-settings')" "0" "dismissal writes nothing to disk"
kill_proxy

echo "=== Run B: quiet path (real registry + env NO_PROXY stripped) ==="
( unset NO_PROXY no_proxy; exec "$EXE" -config "$CFG" -no-tray ) >"$OUT/exe-b.log" 2>&1 &
PROXY_PID=$!
wait_ports || { echo "ABORT: ports never up (B)"; cat "$OUT/exe-b.log"; exit 1; }
sleep 1
curl -s --max-time 10 http://127.0.0.1:18083/__logs/data > "$OUT/data-b.json"
ck "$(grep -c '"hijackRisk"' "$OUT/data-b.json")" "0" "hijackRisk absent (omitempty, quiet)"
ck "$(grep -o '\[proxycheck\]' "$OUT/data-b.json" | wc -l)" "0" "zero proxycheck log lines (quiet)"
kill_proxy

[ $fail -eq 0 ] && echo "EXE TEST PASS" || { echo "EXE TEST FAIL"; exit 1; }
