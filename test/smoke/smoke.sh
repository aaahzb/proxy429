#!/usr/bin/env bash
# Rust port of the Proxy429 end-to-end smoke suite: drives the built release/proxy429.exe against the
# built release/mock429.exe. Historically derived from assets/smoke/smoke-reference.sh on Go tag v2026.12.22.1
# (not on main; assertions here track current red-line behavior). Only host
# bootstrap differs (MSYS PATH, staged config/mock in the scratch dir, no `go build`). Run with MSYS
# sh.exe after `bash build.sh`:  sh.exe test/smoke/smoke.sh
# Lineage smoke v3 (cross-platform, CI-ready): chained same-session requests on Anthropic (18083) + Responses (18084) ports.
# Pairs: a1/a2 plain chain (sess A), b1/b2 cache_control breakpoint migration (sess B),
# c1/c2 interior tail-element growth (sess C), r1/r2 Responses chain. a3 = session-less control.
# Portable: curl-based port probes; cleanup by PID, with a netstat+taskkill port-owner fallback on MSYS only
# (native exe children survive a plain kill there); proxy runs with -no-tray.
# Requires a fresh build first (bash build.sh). CI runs this on ubuntu/windows/macos; locally: bash test/smoke/smoke.sh
# Search: s1 routes via search_fallback (the smoke-sf route's own claudeSearchSummary=forceHigh overrides sf's forceMid
# per field; sf's thinking=low still applies); s2 via enhance_search (legacy summary_*). Both must reach the mock exactly
# once (single-request summary injection, no step1/step2) and return its search answer in one pass (standard client model write-back and thinking-strip exit rules still apply).
# History-quote negatives: s3 quotes the search marker in an earlier user turn (and still carries a web_search tool),
# h1 quotes the compaction prompt in an earlier user turn. Their final user message is ordinary talk, so neither may arm
# search/compaction: no upstream injection, badge fields stay false, and the global searchMarker=true count stays 2.
# Route effort: e1/e3 on a route with effort:max get output_config.effort forced (adaptive shape only), e2 (budget) and
# e4 (route without effort) must reach the mock byte-identical; thinkFrom/thinkTo/think fields drive the model-column effort tags.
# Compact effort: e5 is a genuine compaction request on the same effort:max route and the top-level compactEffort=mid
# must beat that route pin (upstream literal mid, not max or medium) and show max->mid tags after the model name; h1
# (a history quote) must stay unflagged with empty compact result fields.
# Token column: completed rows carry "tokens":"18/50"; the /slow mock holds 1.5s after message_start so a live row and
# a downstream-cancelled row both read 18/- (input seen, tail not yet); the served page swaps the finished table's
# bytes column for this cell with the byte count as its hover title.
# Vars: the config resolves $SMOKE_KEY from the top-level vars section (search_fallback uses it; routes keep a
# literal key) — a green run proves variable expansion works end to end on the real startup path.
# Pattern arrays: smoke-sf is written as "pattern": ["smoke-sf", "smoke-sf-alt"] (desugared into two route copies at
# load) — a green run proves array expansion works end to end alongside vars.
# Grok Build compat: r3 sends the harness's search request shape (fired last, so the pinned flight ids above stay stable).
# Grok search effort: r4 sends the marker-less structural search shape on a claudeSearchThinking:max route (upstream
# must get adaptive+max with sampling knobs dropped, row carries the [Search] badge); r5 is the Codex negative on the
# same route (function tools alongside web_search must keep the client's own thinking shape and no badge).
# Grok title refresh (fixGrokTitleToolsMiss on here): t2 continues t1 on the same session with the title prompt as
# its final user turn and no tools; the upstream body must carry t1's tools, the row titleRefresh=true, the log a
# [titlefix] restored line, and the client-side body must stay tool-less. t3 quotes the marker in history with an
# ordinary final turn — no badge, no injection.
# Grok chat lane: GET /v1/models is NOT a route (the proxy never hands clients a model list); POST
# /v1/chat/completions (streaming and non-streaming, plus the search route) must emit well-formed chat
# chunks / chat.completion with [DONE]; the console row must carry translated=chat. The one-click setup
# console offers exactly two actions per tool (write the proxy config using the client's own built-in
# model names, restore) and one shared row holding the client dropdown plus the context-window and
# compact-threshold inputs; there is no default-model choice. The setup-script smoke asserts the bake
# contract on the real endpoints (base whitelisted, ctx/compact validated, legacy model/catalog/search/
# native parameters ignored, only action=restore accepted), the Grok script's address-only install
# ([endpoints] xai_api_base_url, an old script's models_base_url deleted, [features] remote_fetch =
# false), the one-time cleanup of v1 model entries (values restored from the pre-install backup), the
# [session] compact threshold and per-model context_window writes (planted `grok models` stub, plus an
# enumeration-failure run), the emptied manifest and idempotency; a functional Claude Code sh run in an
# isolated HOME (marked rc block + window export + manifest, idempotent rerun, restore); and a functional
# Codex sh run in an isolated CODEX_HOME (config.toml rebuilt as a fresh Codex install: permission/trust
# settings only plus the provider wiring, the model_context_window / model_auto_compact_token_limit pair and
# configuration-only web access - web_search = "live" with supports_standalone_web_search = true and
# [features] standalone_web_search = true; no model
# pin, no model catalog and no model name, so Codex keeps its own built-in model names), window refresh
# reruns via config.toml.prev, the user models.json and proxy429-models.json left byte-exact through
# install/rerun/restore, deletion of the leftover catalog an older script version wrote (only when its
# manifest claims it), UTF-8 BOM / inline-comment parsing on the two-action menu's install option, and
# restore back to the original bytes.
set -u
export PATH="/usr/bin:/usr/local/bin:$PATH"
cd "$(dirname "$0")/../.."
ROOT_WIN="$(pwd -W 2>/dev/null || pwd)"
CFG_SRC="$ROOT_WIN/test/smoke/config.json"
# Scratch space outside the checkout: on a machine where the repo sits in a client-synced folder
# (Synology Drive and friends) the filter driver can replay truncate-and-stream writes and flake
# the run with torn logs and stale config images. The dir is kept after a run for post-mortem.
OUT=$(mktemp -d "${TMPDIR:-/tmp}/proxy429-smoke.XXXXXX") || { echo "ABORT: cannot create a work directory"; exit 1; }
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) command -v cygpath >/dev/null 2>&1 && OUT=$(cygpath -m "$OUT") ;;
esac
echo "work dir: $OUT"
# Stage the config in the scratch dir: the proxy writes active-config.txt, program-settings.txt and
# heat.json next to its config, and the checkout must stay clean.
OUT_WIN="$(cd "$OUT" && pwd -W 2>/dev/null || echo "$OUT")"
CFG="$OUT_WIN/config.json"
cp -f "$CFG_SRC" "$CFG" || { echo "ABORT: cannot stage config.json"; exit 1; }

# Shell for the setup scripts under test: a bare `bash` on Windows can be the WSL launcher, which cannot
# see MSYS paths or the planted HOME/GROK_HOME/CODEX_HOME variables. $SHBIN picks one that can.
SHBIN=bash
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*)
  for shc in bash sh; do
    shp=$(command -v "$shc" 2>/dev/null) || continue
    "$shp" -c '[ -d /c/Windows ]' 2>/dev/null && { SHBIN=$shp; break; }
  done ;;
esac
# A reduced MSYS has no coreutils sleep; fall back to PowerShell Start-Sleep (sub-second aware) or ping.
if ! command -v sleep >/dev/null 2>&1; then
  sleep() {
    local s="${1:-1}"
    case "$s" in
      *.*) powershell.exe -NoProfile -Command "Start-Sleep -Milliseconds ([int]($s * 1000))" >/dev/null 2>&1 || ping -n 2 127.0.0.1 >/dev/null 2>&1 ;;
      *) ping -n "$((s + 1))" 127.0.0.1 >/dev/null 2>&1 ;;
    esac
  }
fi

EXE_SUFFIX=""
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) EXE_SUFFIX=".exe" ;; esac
EXE="release/proxy429$EXE_SUFFIX"
[ -f "$EXE" ] || EXE="release/Proxy429.app/Contents/MacOS/proxy429" # macOS build.sh moves the binary into the .app
[ -f "$EXE" ] || { echo "ABORT: no built proxy found (run bash build.sh first)"; exit 1; }

# curl-based probe: any HTTP answer (even 404/429) means occupied; connection refused (exit 7) means free.
probe() { curl -s -o /dev/null --max-time 1 "http://127.0.0.1:$1$2"; }
for p in 9099 18083 18084; do
  if probe "$p" /; then echo "ABORT: $p already listening"; exit 1; fi
done

MOCK_PID=""
PROXY_PID=""
# MSYS kill does not reliably terminate native exe children, and wait would then block on the orphan
# forever: force-kill whoever still owns the smoke ports (by Windows PID from netstat) before waiting.
cleanup() {
  for pid in $MOCK_PID $PROXY_PID; do [ -n "$pid" ] && kill "$pid" 2>/dev/null; done
  case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*)
    for p in 9099 18083 18084; do
      pid=$(netstat -ano 2>/dev/null | grep -E ":$p .*LISTENING" | awk '{print $NF}' | head -1)
      [ -n "$pid" ] && taskkill //F //PID "$pid" >/dev/null 2>&1
    done ;;
  esac
  wait 2>/dev/null
  true
}
trap cleanup EXIT

# Rust port: stage the prebuilt mock429 binary (same routes/SSE as Go test/mock_429.go; honors MOCK429_LISTEN).
MOCK_SRC="release/mock429$EXE_SUFFIX"
[ -f "$MOCK_SRC" ] || MOCK_SRC="target/release/mock429$EXE_SUFFIX"
[ -f "$MOCK_SRC" ] || { echo "ABORT: no built mock429 found (run bash build.sh first)"; exit 1; }
cp -f "$MOCK_SRC" "$OUT/mock$EXE_SUFFIX" || { echo "ABORT: cannot stage mock429"; exit 1; }
"$OUT/mock$EXE_SUFFIX" >"$OUT/mock.log" 2>&1 &
MOCK_PID=$!
"$EXE" -config "$CFG" -no-tray &
PROXY_PID=$!

ok=0
i=0
while [ "$i" -lt 60 ]; do
  i=$((i + 1))
  a=0; b=0; c=0
  probe 9099 / && a=1        # mock answers 429 on / — fine
  probe 18083 /__logs && b=1 # console endpoint: creates no flight
  probe 18084 / && c=1       # responses mux 404: creates no flight
  [ "$a$b$c" = "111" ] && { ok=1; break; }
  sleep 0.5
done
echo "listeners: 9099=$a 18083=$b 18084=$c"
[ "$ok" = 1 ] || { echo "ABORT: proxy ports never came up"; exit 1; }

# The suite queries archived upstream bodies by id after all requests have run. The product default keeps only the
# last 10 finished streams, which evicts early flights (id 10 was the first casualty once the suite grew to 20).
# Raise it through the product's own status-page endpoint so every id stays queryable.
curl -s --max-time 10 -X POST "http://127.0.0.1:18083/__finishedcap" -H "Content-Type: application/json" -d '{"n":60}' | grep -q '"ok":true' || { echo "ABORT: could not raise finished-stream cap"; exit 1; }

# Anthropic port: metadata.user_id inner-JSON session_id (escaped quotes preserved literally).
cat > "$OUT/a1.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-A\"}"},"messages":[{"role":"user","content":"A"}]}
EOF
cat > "$OUT/a2.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-A\"}"},"messages":[{"role":"user","content":"A"},{"role":"assistant","content":"a1"},{"role":"user","content":"B"}]}
EOF
cat > "$OUT/a3.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"A"}]}
EOF
# b pair: ephemeral cache breakpoint rides the first block in b1 and is gone in b2 (client migration).
cat > "$OUT/b1.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-B\"}"},"messages":[{"role":"user","content":[{"type":"text","text":"BA","cache_control":{"type":"ephemeral"}}]}]}
EOF
cat > "$OUT/b2.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-B\"}"},"messages":[{"role":"user","content":[{"type":"text","text":"BA"}]},{"role":"assistant","content":"b1"},{"role":"user","content":"BB"}]}
EOF
# c pair: last message grows a new block INTERIORLY (before TAIL) — not a byte-prefix extension.
cat > "$OUT/c1.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-C\"}"},"messages":[{"role":"user","content":"CU0"},{"role":"assistant","content":"ca0"},{"role":"user","content":[{"type":"text","text":"CX"},{"type":"text","text":"TAIL"}]}]}
EOF
cat > "$OUT/c2.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"metadata":{"user_id":"{\"session_id\":\"smoke-sess-C\"}"},"messages":[{"role":"user","content":"CU0"},{"role":"assistant","content":"ca0"},{"role":"user","content":[{"type":"text","text":"CX"},{"type":"text","text":"NEW"},{"type":"text","text":"TAIL"}]}]}
EOF
# Responses port: alternating roles (the translator merges adjacent same-role messages otherwise).
cat > "$OUT/r1.json" <<'EOF'
{"model":"gpt-5-codex","stream":true,"prompt_cache_key":"smoke-resp-sess","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"A"}]}]}
EOF
cat > "$OUT/r2.json" <<'EOF'
{"model":"gpt-5-codex","stream":true,"prompt_cache_key":"smoke-resp-sess","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"A"}]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"a1"}]},{"type":"message","role":"user","content":[{"type":"input_text","text":"B"}]}]}
EOF

for n in a1 a2 a3 b1 b2 c1 c2; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "anthropic $n -> HTTP $code"
done
for n in r1 r2; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "responses $n -> HTTP $code"
done

# Classifier split smoke: CC security-monitor prefix + Codex guardian prefix, per-source policy cc=off / codex=low; classifier_route uses mock /think so responses carry thinking blocks (strip differential). g3 exercises a tiny max_output_tokens=64 guardian request whose low upgrade now succeeds on an uncapped upstream max_tokens while the client still sees its original max_output_tokens echoed and no reasoning items.
# g1 (id 10): Responses port, claude-fable-5 + reasoning effort high -> translated to adaptive -> off-normalized, then quietly upgraded to adaptive low upstream (rewrite; thinking stripped on return).
cat > "$OUT/g1.json" <<'EOF'
{"model":"claude-fable-5","stream":true,"instructions":"You are judging one planned coding-agent action.\nAssess it.","reasoning":{"effort":"high"},"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"approve?"}]}]}
EOF
# g2 (id 11): Responses port, bare fable (not adaptive-classified), no reasoning -> off-normalized (fields appended), then quietly upgraded to enabled + budget_tokens=max_tokens-1 (131071, rewrite).
cat > "$OUT/g2.json" <<'EOF'
{"model":"fable","stream":true,"instructions":"You are judging one planned coding-agent action.","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"approve?"}]}]}
EOF
# g3 (id 14, fired after k2 to keep the id order): guardian prefix + budget-class bare fable + max_output_tokens=64 ->
# the upgrade runs with uncapped budget (enabled + budget_tokens 131071 = max_tokens - 1) and upstream max_tokens is lifted to 131072;
# thinking blocks are stripped before returning to the client, whose response still echoes "max_output_tokens":64
# with status "completed" (the upstream cap removal is invisible to the client).
cat > "$OUT/g3.json" <<'EOF'
{"model":"fable","stream":true,"max_output_tokens":64,"instructions":"You are judging one planned coding-agent action.","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"approve?"}]}]}
EOF
# k3 (id 15, fired after g3): Anthropic port, CC prefix + ALREADY thinking disabled + cc=off -> pass-through:
# no reasoning_effort append, no rewrite count (the mode is already enforced; re-applying it would be pointless).
cat > "$OUT/k3.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"system":"You are a security monitor. Check this.","thinking":{"type":"disabled"},"messages":[{"role":"user","content":"x"}]}
EOF
# g4 (id 16, fired after k3): guardian prefix + reasoning effort low -> translated low shape already IS the codex=low
# target -> pass-through: no off detour, no upgrade, no strip (the client asked for thinking, so reasoning blocks stay).
cat > "$OUT/g4.json" <<'EOF'
{"model":"fable","stream":true,"instructions":"You are judging one planned coding-agent action.","reasoning":{"effort":"low"},"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"approve?"}]}]}
EOF
# k1 (id 12): Anthropic port, CC prefix + adaptive + output_config effort high -> cc=off: thinking disabled (rewrite).
cat > "$OUT/k1.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"system":"You are a security monitor. Check this.","thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}
EOF
# k2 (id 13): Anthropic port, CC prefix + enabled budget 2048 -> cc=off rewrites any shape: thinking disabled, budget gone.
cat > "$OUT/k2.json" <<'EOF'
{"model":"smoke","max_tokens":64,"stream":true,"system":"You are a security monitor. Check this.","thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"x"}]}
EOF
for n in g1 g2; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "responses $n -> HTTP $code"
done
for n in k1 k2; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "anthropic $n -> HTTP $code"
done
code=$(curl -s -o "$OUT/g3.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/g3.json")
echo "responses g3 -> HTTP $code"
code=$(curl -s -o "$OUT/k3.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/k3.json")
echo "anthropic k3 -> HTTP $code"
code=$(curl -s -o "$OUT/g4.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/g4.json")
echo "responses g4 -> HTTP $code"

# Search single-request smoke: s1 (id 17) hits route smoke-sf (no_search) -> search_fallback; the route's own
# claudeSearchSummary=forceHigh overrides sf's forceMid per field, while sf's claudeSearchThinking=low still applies.
# s1 asks thinking off (disabled), so the mock thinking block must be stripped from its response; s2 (id 18) hits
# route smoke-enh -> enhance_search legacy path (summary_level=high, summary_thinking -> low) and carries adaptive
# high, so its thinking blocks must pass through untouched.
cat > "$OUT/s1.json" <<'EOF'
{"model":"smoke-sf","max_tokens":8192,"stream":true,"thinking":{"type":"disabled"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: smoke weather"}]}
EOF
cat > "$OUT/s2.json" <<'EOF'
{"model":"smoke-enh","max_tokens":8192,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Perform a web search for the query: smoke transit"}]}
EOF
# s3/h1 history-quote negatives: the marker lives in an earlier user turn, the final user turn is ordinary talk.
# Both ride the default upstream (model matches no route): upstream must receive the history bytes untouched and
# no badge may be set. s3 keeps the web_search tool so it also covers a search-capable request that is no sub-agent.
cat > "$OUT/s3.json" <<'EOF'
{"model":"smoke-hist-search","max_tokens":8192,"stream":true,"tools":[{"type":"web_search_20250305","name":"web_search"}],"messages":[{"role":"user","content":"Pasted detector source for reference: hasSearchSubagentMarker scans for the literal Perform a web search for the query prefix."},{"role":"assistant","content":"Noted."},{"role":"user","content":"Explain that function, no search needed."}]}
EOF
cat > "$OUT/h1.json" <<'EOF'
{"model":"smoke-hist-compact","max_tokens":1024,"stream":true,"messages":[{"role":"user","content":"Earlier prompt to review: CRITICAL: Respond with TEXT ONLY. Do not call any tools. Explain it."},{"role":"assistant","content":"It asks for a plain-text summary."},{"role":"user","content":"Good, continue the original task."}]}
EOF
for n in s1 s2 s3 h1; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "anthropic $n -> HTTP $code"
done

# Route effort pin (e1 id 21, e2 id 22, e3 id 23, e4 id 24): e1/e2/e3 hit route smoke-effort (effort:max), e4 hits
# smoke-noeff (no effort). e1 adaptive+high -> forced max; e2 enabled budget -> untouched; e3 adaptive without
# output_config -> max appended; e4 adaptive+high -> byte-identical pass-through (the route did not opt in).
cat > "$OUT/e1.json" <<'EOF'
{"model":"smoke-effort","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}
EOF
cat > "$OUT/e2.json" <<'EOF'
{"model":"smoke-effort","max_tokens":64,"stream":true,"thinking":{"type":"enabled","budget_tokens":2048},"messages":[{"role":"user","content":"x"}]}
EOF
cat > "$OUT/e3.json" <<'EOF'
{"model":"smoke-effort","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"messages":[{"role":"user","content":"x"}]}
EOF
cat > "$OUT/e4.json" <<'EOF'
{"model":"smoke-noeff","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"high"},"messages":[{"role":"user","content":"x"}]}
EOF
for n in e1 e2 e3 e4; do
  code=$(curl -s -o "$OUT/$n.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/$n.json")
  echo "anthropic $n -> HTTP $code"
done
# e5 (id 25): a genuine compaction request on smoke-effort (effort:max) — the top-level compactEffort=mid beats the
# route pin: adaptive+max is rewritten verbatim to "mid", not max or medium, and only this row carries the compaction flag.
cat > "$OUT/e5.json" <<'EOF'
{"model":"smoke-effort","max_tokens":64,"stream":true,"thinking":{"type":"adaptive"},"output_config":{"effort":"max"},"messages":[{"role":"user","content":"CRITICAL: Respond with TEXT ONLY. Do not call any tools. Your task is to create a detailed summary of the conversation so far."}]}
EOF
code=$(curl -s -o "$OUT/e5.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/e5.json")
echo "anthropic e5 -> HTTP $code"

sleep 1
curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent.json"
curl -s --max-time 10 "http://127.0.0.1:18083/__logs" > "$OUT/page.html"

echo "--- /__recentflights id:last pairs:"
pairs=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | sed -n 's/.*"id":\([0-9]*\).*"last":\([0-9]*\).*/\1:\2/p' | grep -v ':0$' | sort -n | tr '\n' ' ' | sed 's/ $//')
echo "[$pairs]"
# Session chains 2:1, 5:4, 7:6, 9:8 plus session-less classifier chains per upstream model:
# model smoke chain root-to-leaf #12 -> #13 -> #15 (13:12, 15:13) and model fable chain #11 -> #14 -> #16 (14:11, 16:14); #10 claude-fable-5 is a group root.
want="2:1 5:4 7:6 9:8 13:12 14:11 15:13 16:14"
echo "--- page HTML markers (want >=1 each):"
grep -c '&lt;-' "$OUT/page.html"; grep -c 'lastTag' "$OUT/page.html"
echo "--- resp bodies head:"
for n in a1 a2 b1 b2 c1 c2 r1 r2; do echo "[$n] $(head -c 100 "$OUT/$n.resp" | tr -d '\r\n')"; done
echo "--- classifier counters (want classifiers=7 noThink=5, CC 3/2, Codex 4/3; k3/g4 are pass-through hits: counted but not rewritten):"
curl -s --max-time 10 "http://127.0.0.1:18083/__logs/data" > "$OUT/data.json"
grep -o '"classifiers[A-Za-z]*":[0-9]*' "$OUT/data.json" | sort
clsok=1
for kv in '"classifiers":7' '"classifierNoThink":5' '"classifiersCC":3' '"classifierRewritesCC":2' '"classifiersCodex":4' '"classifierRewritesCodex":3'; do
  grep -q "$kv" "$OUT/data.json" || { echo "COUNTER MISSING: $kv"; clsok=0; }
done
up=$(grep -oE '"bytesUp":[0-9]+' "$OUT/data.json" | cut -d: -f2)
down=$(grep -oE '"bytesDown":[0-9]+' "$OUT/data.json" | cut -d: -f2)
echo "--- upstream traffic counters: bytesUp=$up bytesDown=$down (want both >0)"
[ "${up:-0}" -gt 0 ] && [ "${down:-0}" -gt 0 ] || { echo "TRAFFIC COUNTER MISSING/ZERO"; clsok=0; }
grep -q '"heatBase":' "$OUT/data.json" || { echo "HEAT heatBase MISSING"; clsok=0; }
grep -q '"heat":\[\[' "$OUT/data.json" || { echo "HEAT heat ARRAY MISSING"; clsok=0; }
grep -qF 'var heatMetric = 2;' "$OUT/page.html" || { echo "HEAT DEFAULT METRIC NOT OUTPUT"; clsok=0; }
g1up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=10&side=up")
echo "$g1up" | grep -q '"type":"adaptive"' && echo "$g1up" | grep -q '"effort":"low"' || { echo "G1 LOW REWRITE MISSING"; clsok=0; }
k1up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=12&side=up")
echo "$k1up" | grep -q '"type":"disabled"' || { echo "K1 OFF REWRITE MISSING"; clsok=0; }
g2up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=11&side=up")
echo "$g2up" | grep -q '"budget_tokens":131071' || { echo "G2 LOW UPGRADE MISSING (want enabled+budget_tokens=131071)"; clsok=0; }
! echo "$g2up" | grep -q 'output_config' || { echo "G2 UNEXPECTED output_config"; clsok=0; }
k2up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=13&side=up")
echo "$k2up" | grep -q '"type":"disabled"' && ! echo "$k2up" | grep -q 'budget_tokens' || { echo "K2 OFF REWRITE WRONG"; clsok=0; }
g3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=14&side=up")
! echo "$g3up" | grep -q '"type":"disabled"' || { echo "G3 LOW UPGRADE SHOULD NOT STAY DISABLED"; clsok=0; }
echo "$g3up" | grep -q '"budget_tokens":131071' || { echo "G3 UPGRADE BUDGET MISSING (uncapped budget 131071 = max_tokens-1)"; clsok=0; }
echo "$g3up" | grep -q '"max_tokens":131072' || { echo "G3 UPSTREAM MAX_TOKENS MUST BE LIFTED TO 131072"; clsok=0; }
k3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=15&side=up")
echo "$k3up" | grep -q '"type":"disabled"' || { echo "K3 THINKING LOST (pass-through must keep disabled)"; clsok=0; }
! echo "$k3up" | grep -q 'reasoning_effort' || { echo "K3 REDUNDANT APPEND (already-off must pass through untouched)"; clsok=0; }
grep -q 'thinking_delta' "$OUT/k3.resp" || { echo "K3 THINKING SHOULD PASS THROUGH (off never strips)"; clsok=0; }
g4up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=16&side=up")
! echo "$g4up" | grep -q '"type":"disabled"' || { echo "G4 OFF DETOUR (already-low must not be off-normalized)"; clsok=0; }
grep -q '"type":"reasoning"' "$OUT/g4.resp" || { echo "G4 REASONING SHOULD PASS THROUGH (already-low never strips)"; clsok=0; }
grep -q 'thinking_delta' "$OUT/k1.resp" || { echo "K1 THINKING SHOULD PASS THROUGH (off never strips)"; clsok=0; }
grep -q 'thinking_delta' "$OUT/k2.resp" || { echo "K2 THINKING SHOULD PASS THROUGH (off never strips)"; clsok=0; }
grep -q '"type":"reasoning"' "$OUT/g1.resp" && { echo "G1 REASONING NOT STRIPPED"; clsok=0; }
grep -q '"type":"reasoning"' "$OUT/g2.resp" && { echo "G2 REASONING NOT STRIPPED"; clsok=0; }
! grep -q '"type":"reasoning"' "$OUT/g3.resp" || { echo "G3 UPGRADED REASONING SHOULD BE STRIPPED"; clsok=0; }
grep -qE '"max_output_tokens":[[:space:]]*64' "$OUT/g3.resp" || { echo "G3 DOWNSTREAM max_output_tokens:64 MUST BE ECHOED UNCHANGED"; clsok=0; }
grep -qE '"status":[[:space:]]*"completed"' "$OUT/g3.resp" || { echo "G3 DOWNSTREAM STATUS MUST BE completed"; clsok=0; }
grep -qE "off-.{1,10}low" "$OUT/recent.json" || { echo "OFF->LOW BADGE MISSING in recent.json"; clsok=0; }
# --- search single-request assertions (s1 id 17 = route claudeSearchSummary overriding sf per field; s2 id 18 = legacy via enhance_search):
searchok=1
s1up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=17&side=up")
echo "$s1up" | grep -q 'Perform a web search for the query: smoke weather' || { echo "S1 MARKER LOST upstream"; searchok=0; }
echo "$s1up" | grep -q 'After performing the web search' || { echo "S1 INJECTION MISSING"; searchok=0; }
echo "$s1up" | grep -q 'detailed comprehensive plaintext summary' || { echo "S1 ROUTE OVERRIDE NOT HIGH"; searchok=0; }
echo "$s1up" | grep -q 'medium-detail' && { echo "S1 SF FORCEMID LEAKED (route override lost)"; searchok=0; }
echo "$s1up" | grep -q '"type":"adaptive"' && echo "$s1up" | grep -q '"effort":"low"' || { echo "S1 THINKING-LOW REWRITE MISSING (want adaptive+low)"; searchok=0; }
echo "$s1up" | grep -q '"max_tokens":131072' || { echo "S1 SEARCH THINKING REWRITE MUST LIFT MAX_TOKENS TO 131072"; searchok=0; }
echo "$s1up" | grep -q '"model":"searchmodel"' || { echo "S1 FALLBACK MODEL SWAP MISSING"; searchok=0; }
s2up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=18&side=up")
echo "$s2up" | grep -q 'Perform a web search for the query: smoke transit' || { echo "S2 MARKER LOST upstream"; searchok=0; }
echo "$s2up" | grep -q 'After performing the web search' || { echo "S2 INJECTION MISSING"; searchok=0; }
echo "$s2up" | grep -q 'detailed comprehensive plaintext summary' || { echo "S2 LEVEL NOT HIGH"; searchok=0; }
echo "$s2up" | grep -q 'data points, direct quotes' || { echo "S2 HIGH WORDING MISSING"; searchok=0; }
echo "$s2up" | grep -q 'verbatim' && { echo "S2 UNEXPECTED VERBATIM (max-only wording leaked)"; searchok=0; }
echo "$s2up" | grep -q '"type":"adaptive"' && echo "$s2up" | grep -q '"effort":"low"' || { echo "S2 LEGACY summary_thinking->low MISSING (want adaptive+low)"; searchok=0; }
for n in s1 s2; do
  grep -q 'server_tool_use' "$OUT/$n.resp" || { echo "$n RESPONSE NOT A SEARCH ANSWER (server_tool_use missing)"; searchok=0; }
  grep -q 'web_search_tool_result' "$OUT/$n.resp" || { echo "$n RESPONSE MISSING web_search_tool_result"; searchok=0; }
  grep -q 'Result 1: smoke summary' "$OUT/$n.resp" || { echo "$n SUMMARY TEXT NOT PASSED THROUGH"; searchok=0; }
done
! grep -q 'thinking_delta' "$OUT/s1.resp" || { echo "S1 THINKING NOT STRIPPED (its client asked thinking off)"; searchok=0; }
grep -q 'thinking_delta' "$OUT/s2.resp" || { echo "S2 THINKING MISSING (its client carries adaptive: must pass through)"; searchok=0; }
scount=$(grep -c 'mode=search' "$OUT/mock.log")
echo "mock mode=search POST count: $scount (want 2: one per request, no step2)"
[ "$scount" = "2" ] || { echo "SEARCH UPSTREAM POST COUNT WRONG (two-step machinery alive?)"; searchok=0; }
slog=$(grep -o 'standalone search sub-agent request' "$OUT/data.json" | wc -l | tr -d ' ')
echo "[searchsum] single-request log lines: $slog (want 2)"
[ "$slog" = "2" ] || { echo "SEARCHSUM LOG LINES WRONG"; searchok=0; }
# --- status-page badge fields: recentflights JSON carries the badge data, the served page carries the badge JS ---
smark=$(grep -o '"searchMarker":true' "$OUT/recent.json" | wc -l | tr -d ' ')
slvl=$(grep -o '"searchLevel":"high"' "$OUT/recent.json" | wc -l | tr -d ' ')
sthk=$(grep -o '"thinkTo":"low"' "$OUT/recent.json" | wc -l | tr -d ' ')
echo "badge fields in recent.json: searchMarker=true x$smark, searchLevel=high x$slvl, thinkTo=low x$sthk (want 2/2/2)"
[ "$smark" = "2" ] && [ "$slvl" = "2" ] && [ "$sthk" = "2" ] || { echo "SEARCH BADGE FIELDS WRONG in recent.json"; searchok=0; }
grep -qF 'SearchSummary-' "$OUT/page.html" || { echo "SearchSummary BADGE JS MISSING in served page"; searchok=0; }
grep -qF 'function modelChainHtml(f){' "$OUT/page.html" || { echo "MODEL CHAIN BADGE JS MISSING in served page"; searchok=0; }
grep -qF 'function apiCell(translated){' "$OUT/page.html" || { echo "API ORIGIN-ONLY CELL JS MISSING in served page"; searchok=0; }
grep -qF '#flights col.flc2 { width:98px; }' "$OUT/page.html" || { echo "NARROW 98px API COLUMN CSS MISSING in served page"; searchok=0; }
[ "$searchok" = 1 ] && echo "SEARCH SMOKE PASS" || { echo "SEARCH SMOKE FAIL"; exit 1; }

# --- history-quote negative fixtures (s3 id 19, h1 id 20): a marker quoted in conversation history must not arm
# search or compaction. Rows are located by their unique model names, not by fixed ids.
hqok=1
srow=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"model":"smoke-hist-search"')
hrow=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"model":"smoke-hist-compact"')
sid=$(echo "$srow" | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
[ -n "$sid" ] || { echo "S3 ROW MISSING (model smoke-hist-search)"; hqok=0; }
echo "$srow" | grep -q '"searchMarker":false' || { echo "S3 SEARCH MARKER FALSE POSITIVE"; hqok=0; }
echo "$srow" | grep -q '"searchPrompt":""' || { echo "S3 SEARCH PROMPT MUST STAY EMPTY"; hqok=0; }
echo "$srow" | grep -q '"searchGuard":false' || { echo "S3 SEARCH GUARD FALSE POSITIVE"; hqok=0; }
[ -n "$hrow" ] || { echo "H1 ROW MISSING (model smoke-hist-compact)"; hqok=0; }
echo "$hrow" | grep -q '"compaction":false' || { echo "H1 COMPACTION FALSE POSITIVE"; hqok=0; }
echo "$hrow" | grep -q '"compactSave":""' || { echo "H1 COMPACT SAVE MUST STAY EMPTY"; hqok=0; }
echo "$hrow" | grep -q '"compactSavePct":""' || { echo "H1 COMPACT SAVE PERCENT MUST STAY EMPTY"; hqok=0; }
ccount=$(grep -o '"compaction":true' "$OUT/recent.json" | wc -l | tr -d ' ')
echo "compaction=true rows in recent.json: $ccount (want 1: only the e5 compact request)"
[ "$ccount" = "1" ] || { echo "HISTORY QUOTE FLAGGED AS COMPACTION (or the e5 compact row is missing)"; hqok=0; }
if [ -n "$sid" ]; then
  s3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$sid&side=up")
  echo "$s3up" | grep -q 'Perform a web search for the query' || { echo "S3 HISTORY QUOTE LOST upstream"; hqok=0; }
  mcount=$(echo "$s3up" | grep -o 'Perform a web search for the query' | wc -l | tr -d ' ')
  echo "S3 marker occurrences upstream: $mcount (want 1, the history quote only)"
  [ "$mcount" = "1" ] || { echo "S3 MARKER COUNT WRONG upstream"; hqok=0; }
  ! echo "$s3up" | grep -q 'After performing the web search' || { echo "S3 GUARD INJECTED AT HISTORY QUOTE"; hqok=0; }
  ! echo "$s3up" | grep -q 'detailed comprehensive plaintext summary' || { echo "S3 SUMMARY INJECTED AT HISTORY QUOTE"; hqok=0; }
  echo "$s3up" | grep -q 'Explain that function, no search needed.' || { echo "S3 FINAL MESSAGE LOST upstream"; hqok=0; }
fi
[ "$hqok" = 1 ] && echo "HISTORY-QUOTE NEGATIVE SMOKE PASS" || { echo "HISTORY-QUOTE NEGATIVE SMOKE FAIL"; exit 1; }

# --- route effort pin: e1 (id 21) / e2 (id 22) / e3 (id 23) hit smoke-effort (effort:max); e4 (id 24) hits smoke-noeff.
# Only adaptive bodies are rewritten (e1 in place, e3 appended); a budget body and a route without effort pass untouched.
efok=1
e1up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=21&side=up")
echo "$e1up" | grep -q '"effort":"max"' && ! echo "$e1up" | grep -q '"effort":"high"' || { echo "E1 EFFORT NOT FORCED TO MAX"; efok=0; }
echo "$e1up" | grep -q '"max_tokens":131072' || { echo "E1 EFFORT PIN MUST LIFT TINY MAX_TOKENS TO 131072"; efok=0; }
e2up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=22&side=up")
echo "$e2up" | grep -q '"budget_tokens":2048' && ! echo "$e2up" | grep -q 'output_config' || { echo "E2 BUDGET BODY TOUCHED"; efok=0; }
echo "$e2up" | grep -q '"max_tokens":131072' || { echo "E2 BUDGET BODY MAX_TOKENS ALSO UNCONDITIONALLY LIFTED TO 131072"; efok=0; }
e3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=23&side=up")
echo "$e3up" | grep -q '"effort":"max"' || { echo "E3 OUTPUT_CONFIG NOT APPENDED"; efok=0; }
echo "$e3up" | grep -q '"max_tokens":131072' || { echo "E3 APPENDED EFFORT PIN MUST LIFT MAX_TOKENS TO 131072"; efok=0; }
e4up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=24&side=up")
echo "$e4up" | grep -q '"effort":"high"' && ! echo "$e4up" | grep -q '"effort":"max"' || { echo "E4 NO-EFFORT ROUTE REWROTE THE EFFORT"; efok=0; }
echo "$e4up" | grep -q '"max_tokens":131072' || { echo "E4 ADAPTIVE BODY ON NO-EFFORT ROUTE STILL UNCAPPED TO 131072 UPSTREAM"; efok=0; }
eto=$(grep -o '"thinkTo":"max"' "$OUT/recent.json" | wc -l | tr -d ' ')
efrom=$(grep -o '"thinkFrom":"high"' "$OUT/recent.json" | wc -l | tr -d ' ')
efromad=$(grep -o '"thinkFrom":"adaptive"' "$OUT/recent.json" | wc -l | tr -d ' ')
eflog=$(grep -o 'adaptive thinking effort forced' "$OUT/data.json" | wc -l | tr -d ' ')
# thinkFrom=high counts e1 plus the earlier s2 search rewrite (its client carried adaptive+high); adaptive is e3's "from".
# The compact log line contains the same substring, so the count is 3 (e1, e3, e5).
echo "effort badges: thinkTo=max x$eto, thinkFrom=high x$efrom, thinkFrom=adaptive x$efromad, log lines x$eflog (want 2/2/1/3)"
[ "$eto" = "2" ] && [ "$efrom" = "2" ] && [ "$efromad" = "1" ] && [ "$eflog" = "3" ] || { echo "EFFORT BADGE/LOG COUNTS WRONG"; efok=0; }
# Model column tags are rendered by modelChainHtml from origModel/think/thinkFrom/thinkTo:
# e1 (high->max) carries think=max, thinkFrom=high, thinkTo=max; e2 budget body is untouched so think="on 2048" (no
# unapplied [max] tag); e4 on smoke-noeff keeps think="high" with empty thinkTo. The served page renders [max]/[low] etc.
# after the model names in the model column while the 98px API column holds protocol origin only.
emodel=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"origModel":"smoke-effort"' | grep -c '"think":"max".*"thinkFrom":"high".*"thinkTo":"max"' | tr -d ' ')
e2model=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"origModel":"smoke-effort"' | grep -c '"think":"on 2048"' | tr -d ' ')
eno_eff=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"origModel":"smoke-noeff"' | grep -c '"think":"high"' | tr -d ' ')
echo "effort model column fields: e1 think=max/from=high/to=max x$emodel, e2 think=on 2048 x$e2model, e4 think=high x$eno_eff (want 1/1/1)"
[ "$emodel" = "1" ] && [ "$e2model" = "1" ] && [ "$eno_eff" = "1" ] || { echo "EFFORT MODEL COLUMN FIELDS WRONG"; efok=0; }
# e5 (id 25): compactEffort=mid beats the route's effort:max on a genuine compaction request. The upstream body must
# carry literal mid verbatim (neither max nor medium nor high), the row must carry compaction, origModel=smoke-effort
# with thinkFrom=max, thinkTo=mid and think=mid (modelChainHtml renders two-tone smoke-effort[max->mid] on the model
# name, with no override by the route [max]), and the compact [effort] log line appears exactly once.
e5up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=25&side=up")
echo "$e5up" | grep -q '"effort":"mid"' && ! echo "$e5up" | grep -q '"effort":"max"' && ! echo "$e5up" | grep -q '"effort":"medium"' || { echo "E5 COMPACTEFFORT DID NOT BEAT ROUTE MAX VERBATIM"; efok=0; }
echo "$e5up" | grep -q '"max_tokens":131072' || { echo "E5 COMPACTEFFORT PIN MUST LIFT TINY MAX_TOKENS TO 131072"; efok=0; }
e5row=$(sed 's/},{/}\n{/g' "$OUT/recent.json" | grep '"id":25,')
echo "$e5row" | grep -q '"compaction":true' || { echo "E5 COMPACTION FLAG MISSING"; efok=0; }
echo "$e5row" | grep -q '"origModel":"smoke-effort"' && echo "$e5row" | grep -q '"think":"mid"' || { echo "E5 COMPACTEFFORT MODEL TAG FIELDS MISSING"; efok=0; }
echo "$e5row" | grep -q '"thinkFrom":"max"' && echo "$e5row" | grep -q '"thinkTo":"mid"' || { echo "E5 MODEL EFFORT PAIR WRONG (want max->mid)"; efok=0; }
echo "$e5row" | grep -q '"think":"max"' && { echo "E5 ACTUAL THINK STILL MAX INSTEAD OF MID"; efok=0; }
clog=$(grep -o 'compact adaptive thinking effort forced' "$OUT/data.json" | wc -l | tr -d ' ')
echo "compact effort log lines: $clog (want 1)"
[ "$clog" = "1" ] || { echo "E5 COMPACT EFFORT LOG LINE WRONG"; efok=0; }
grep -qF "f.compactSavePct?' '+esc(f.compactSavePct):''" "$OUT/page.html" || { echo "COMPACT-SAVE BADGE JS MISSING in served page"; efok=0; }
grep -qF 'if(f.tokenCapDrop)' "$OUT/page.html" || { echo "TOKEN CAP DROP BADGE JS MISSING in served page"; efok=0; }
[ "$efok" = 1 ] && echo "EFFORT SMOKE PASS" || { echo "EFFORT SMOKE FAIL"; exit 1; }

# --- sequence_number: every translated Responses SSE event carries the Responses API's per-stream
# event counter, 0-based and +1 per event (strict clients validate it). r1/r2 are live translations
# through the Responses port; their raw bodies must number every event exactly 0..N-1 in order.
seqok=1
for f in r1 r2; do
  body="$OUT/$f.resp"
  seqnev=$(grep -c '^event: response\.' "$body" | tr -d ' ')
  seqnum=$(grep -c '"sequence_number":' "$body" | tr -d ' ')
  seqvals=$(grep -o '"sequence_number":[0-9]*' "$body" | sed 's/.*://' | tr '\n' ' ')
  seqwant=$(awk -v n="${seqnev:-0}" 'BEGIN{for(i=0;i<n;i++) printf "%d ", i}')
  echo "seq $f: events=$seqnev numbered=$seqnum values=[$seqvals]"
  [ "${seqnev:-0}" -ge 5 ] || { echo "SEQ $f: TOO FEW EVENTS"; seqok=0; }
  [ "${seqnev:-0}" = "${seqnum:-0}" ] || { echo "SEQ $f: NOT EVERY EVENT NUMBERED"; seqok=0; }
  [ "$seqvals" = "$seqwant" ] || { echo "SEQ $f: VALUES NOT 0..N-1 IN ORDER"; seqok=0; }
done
[ "$seqok" = 1 ] && echo "SEQUENCE SMOKE PASS" || { echo "SEQUENCE SMOKE FAIL"; exit 1; }

# --- token in/out column: a completed stream shows 18/50 (mock message_start 10+5+3=18, message_delta ends at 50);
# the /slow mock holds 1.5s after message_start so an in-flight row shows the head's 18 with the tail still "-",
# and a downstream cancel in that window archives the same 18/- (the display keeps it while the aggregates roll
# back). The served page swaps the bytes column for this cell on finished rows, with bytes as the hover title.
tokok=1
grep -q '"tokens":"18/50"' "$OUT/recent.json" || { echo "TOKENS COMPLETE ROW MISSING (want 18/50)"; tokok=0; }
trows=$(grep -o '"id":' "$OUT/recent.json" | wc -l | tr -d ' ')
tcells=$(grep -o '"tokens":"' "$OUT/recent.json" | wc -l | tr -d ' ')
echo "recent token cells: $tcells / $trows rows (want equal, every row carries one)"
[ "$trows" -gt 0 ] && [ "$trows" = "$tcells" ] || { echo "TOKENS FIELD MISSING ON SOME ROWS"; tokok=0; }
grep -q '"tokens":""' "$OUT/recent.json" && { echo "TOKENS EMPTY VALUE MUST NOT RENDER (unseen is \"-\")"; tokok=0; }
# The console language follows the environment (zh on a zh Windows profile, en elsewhere, e.g. WSL CI),
# so the header check accepts either language's label.
grep -qF '<th>token 入/出' "$OUT/page.html" || grep -qF '<th>token in/out' "$OUT/page.html" || { echo "TOKENS HEADER MISSING in served page"; tokok=0; }
grep -qF 'function tokensCell(' "$OUT/page.html" || { echo "TOKENS CELL JS MISSING in served page"; tokok=0; }
grep -qF 'tokensCell(f.tokens, f.bytes)' "$OUT/page.html" || { echo "TOKENS BYTES-REPLACEMENT JS MISSING in served page"; tokok=0; }
# The status input card is the uncached-only counter: its label and hover title must explain the
# total-input formula, whichever language the environment serves.
grep -qF "card('输入（未命中）'" "$OUT/page.html" || grep -qF "card('Input (uncached)'" "$OUT/page.html" || { echo "UNCACHED INPUT CARD MISSING in served page"; tokok=0; }
grep -qF '未命中缓存的新鲜输入 token' "$OUT/page.html" || grep -qF 'Fresh input tokens that missed the cache' "$OUT/page.html" || { echo "UNCACHED INPUT CARD TITLE MISSING in served page"; tokok=0; }
cat > "$OUT/t1.json" <<'EOF'
{"model":"smoke-slow","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"T"}]}
EOF
curl -s -o "$OUT/t1.resp" --max-time 20 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/t1.json" &
t1pid=$!
# Poll instead of a fixed sleep: the /slow mock holds 1.5s after message_start, so finding the value
# early finishes early and a loaded machine still has the whole window before the first delta.
ltok=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  ltok=$(curl -s --max-time 5 "http://127.0.0.1:18083/__logs/data" | grep -o '"tokens":"[^"]*"' | head -1)
  [ "$ltok" = '"tokens":"18/-"' ] && break
  sleep 0.1
done
echo "live in-flight token cell: ${ltok:-<none>} (want \"tokens\":\"18/-\")"
[ "$ltok" = '"tokens":"18/-"' ] || { echo "IN-FLIGHT TOKENS LIVE VALUE WRONG"; tokok=0; }
wait "$t1pid" 2>/dev/null || true
grep -q 'message_stop' "$OUT/t1.resp" || { echo "T1 SLOW STREAM DID NOT COMPLETE"; tokok=0; }
cat > "$OUT/t2.json" <<'EOF'
{"model":"smoke-slow","max_tokens":64,"stream":true,"messages":[{"role":"user","content":"T"}]}
EOF
curl -s -o /dev/null --max-time 20 -X POST "http://127.0.0.1:18083/v1/messages" -H "Content-Type: application/json" --data-binary "@$OUT/t2.json" &
t2pid=$!
# Cancel only once the proxy has parsed message_start (the in-flight row reads 18/-), so the archived
# row is deterministic; a wall-clock cutoff would race connect/parse on a loaded machine.
for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
  [ "$(curl -s --max-time 5 "http://127.0.0.1:18083/__logs/data" | grep -o '"tokens":"18/-"' | head -1)" = '"tokens":"18/-"' ] && break
  sleep 0.05
done
kill "$t2pid" 2>/dev/null || true
wait "$t2pid" 2>/dev/null || true
# The 499 row lands after the cancel; poll for the newest smoke-slow 499 row instead of a fixed sleep.
cancelled=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 5 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent2.json"
  cancelled=$(sed 's/},{/}\n{/g' "$OUT/recent2.json" | grep '"model":"smoke-slow"' | grep '"status":499' | head -1)
  [ -n "$cancelled" ] && break
  sleep 0.2
done
echo "$cancelled" | grep -q '"tokens":"18/-"' || { echo "INTERRUPTED ROW MUST KEEP 18/- (got: ${cancelled:-no smoke-slow 499 row})"; tokok=0; }
[ "$tokok" = 1 ] && echo "TOKENS SMOKE PASS" || { echo "TOKENS SMOKE FAIL"; exit 1; }

# --- Grok Build compat: the harness-search request shape through the search-shaped mock must translate into
# items Grok's strict serde accepts (paired query on the result item's action, url_citation spanning the answer
# text in UTF-16 units — the mock's 😀 makes 26 differ from the rune/byte counts — and filters repaired then
# mapped to allowed_domains upstream). Fired at the very end so the pinned flight ids above (17..25) stay stable.
grokok=1
cat > "$OUT/r3.json" <<'EOF'
{"model":"smoke-rs","stream":true,"prompt_cache_key":"smoke-grok-sess","input":"groky search","tools":[{"type":"web_search","filters":{"allowed_domains":["example.com","https://Example.com/"]}}],"store":false,"temperature":0.1,"top_p":0.95,"max_output_tokens":8192}
EOF
code=$(curl -s -o "$OUT/r3.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/r3.json")
echo "responses r3 -> HTTP $code"
[ "$code" = "200" ] || { echo "R3 HTTP NOT 200"; grokok=0; }
grep -q '"type":"web_search_call"' "$OUT/r3.resp" || { echo "R3 NO web_search_call ITEM"; grokok=0; }
grep -qF '"action":{"query":"smoke","sources":[{"type":"url","url":"https://example.com/smoke"}],"type":"search"}' "$OUT/r3.resp" || { echo "R3 RESULT ITEM MISSING PAIRED QUERY (Grok serde requires it)"; grokok=0; }
grep -qF '"end_index":26,"start_index":0,"title":"Smoke Result","type":"url_citation","url":"https://example.com/smoke"' "$OUT/r3.resp" || { echo "R3 URL_CITATION ANNOTATION MISSING/WRONG SPAN"; grokok=0; }
grep -q 'Result 1: smoke summary' "$OUT/r3.resp" || { echo "R3 ANSWER TEXT LOST"; grokok=0; }
# Upstream body: allowed_domains mapped through; blocked_domains must not ride along (Anthropic rejects both).
rid=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent3.json"
  rid=$(sed 's/},{/}\n{/g' "$OUT/recent3.json" | grep '"model":"smoke-rs"' | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
  [ -n "$rid" ] && break
  sleep 0.2
done
[ -n "$rid" ] || { echo "R3 ROW MISSING in recentflights"; grokok=0; }
if [ -n "$rid" ]; then
  r3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$rid&side=up")
  echo "$r3up" | grep -qF '"allowed_domains":["example.com"]' || { echo "R3 FILTERS NOT MAPPED UPSTREAM"; grokok=0; }
  echo "$r3up" | grep -q 'blocked_domains' && { echo "R3 BLOCKED_DOMAINS LEAKED"; grokok=0; }
fi
[ "$grokok" = 1 ] && echo "GROK COMPAT SMOKE PASS" || { echo "GROK COMPAT SMOKE FAIL"; exit 1; }

# --- Grok search effort control: the structural search shape (hosted web_search tools only, one fresh query
# string, no marker) is recognized on the client's own body, so a route's claudeSearchThinking rewrites the
# translated upstream body to adaptive+effort max (sampling knobs dropped) while the [Search] badge marks the
# row; a Codex turn with function tools on the same route keeps its own thinking shape and carries no badge.
groksearcheff=1
cat > "$OUT/r4.json" <<'EOF'
{"model":"smoke-grok-eff","input":"smoke effort query","tools":[{"type":"web_search","filters":{}}],"store":false,"temperature":0.10000000149011612,"top_p":0.949999988079071,"max_output_tokens":8192}
EOF
code=$(curl -s -o "$OUT/r4.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/r4.json")
echo "responses r4 -> HTTP $code"
[ "$code" = "200" ] || { echo "R4 HTTP NOT 200"; groksearcheff=0; }
grep -q 'Result 1: smoke summary' "$OUT/r4.resp" || { echo "R4 ANSWER TEXT LOST"; groksearcheff=0; }
r4id=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent4.json"
  r4id=$(sed 's/},{/}\n{/g' "$OUT/recent4.json" | grep '"model":"smoke-grok-eff"' | grep '"searchMarker":true' | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
  [ -n "$r4id" ] && break
  sleep 0.2
done
[ -n "$r4id" ] || { echo "R4 ROW MISSING OR BADGE UNSET"; groksearcheff=0; }
if [ -n "$r4id" ]; then
  r4up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$r4id&side=up")
  echo "$r4up" | grep -q '"type":"adaptive"' || { echo "R4 UPSTREAM NOT ADAPTIVE"; groksearcheff=0; }
  echo "$r4up" | grep -q '"effort":"max"' || { echo "R4 UPSTREAM EFFORT NOT MAX"; groksearcheff=0; }
  echo "$r4up" | grep -q '"temperature"' && { echo "R4 TEMPERATURE SURVIVED THE REWRITE"; groksearcheff=0; }
  echo "$r4up" | grep -q '"top_p"' && { echo "R4 TOP_P SURVIVED THE REWRITE"; groksearcheff=0; }
fi
# r5 negative: a Codex turn (function tools alongside web_search) on the same route keeps its own thinking.
cat > "$OUT/r5.json" <<'EOF'
{"model":"smoke-grok-eff-neg","stream":true,"input":[{"type":"message","role":"user","content":"smoke codex turn"}],"tools":[{"type":"web_search"},{"type":"function","name":"shell","parameters":{"type":"object","properties":{}}}],"reasoning":{"effort":"high"}}
EOF
code=$(curl -s -o "$OUT/r5.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/r5.json")
echo "responses r5 -> HTTP $code"
[ "$code" = "200" ] || { echo "R5 HTTP NOT 200"; groksearcheff=0; }
r5row=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent5.json"
  r5row=$(sed 's/},{/}\n{/g' "$OUT/recent5.json" | grep '"model":"smoke-grok-eff-neg"' | head -1)
  [ -n "$r5row" ] && break
  sleep 0.2
done
[ -n "$r5row" ] || { echo "R5 ROW MISSING"; groksearcheff=0; }
echo "$r5row" | grep -q '"searchMarker":false' || { echo "R5 FALSE POSITIVE SEARCH BADGE"; groksearcheff=0; }
r5id=$(echo "$r5row" | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
if [ -n "$r5id" ]; then
  r5up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$r5id&side=up")
  echo "$r5up" | grep -q '"effort":"max"' && { echo "R5 CODEX TURN GOT THE SEARCH LEVEL"; groksearcheff=0; }
  echo "$r5up" | grep -q '"type":"enabled"' || { echo "R5 CODEX TURN THINKING NOT ENABLED"; groksearcheff=0; }
  echo "$r5up" | grep -q '"max_tokens":131072' || { echo "R5 CODEX TURN MAX_TOKENS NOT 131072"; groksearcheff=0; }
  echo "$r5up" | grep -q '"budget_tokens":131071' || { echo "R5 CODEX TURN BUDGET NOT UNCAPPED MAX_TOKENS-1 (131071)"; groksearcheff=0; }
fi
[ "$groksearcheff" = 1 ] && echo "GROK SEARCH EFFORT SMOKE PASS" || { echo "GROK SEARCH EFFORT SMOKE FAIL"; exit 1; }

# --- Grok title refresh (fixGrokTitleToolsMiss, on in this config): t2 continues t1 on the same session and
# replays the conversation plus the title prompt without a tools list. The proxy must splice t1's tools into
# the body actually sent upstream (side=up), log [titlefix] ... restored 1 tools from parent, and flag the row
# titleRefresh=true; the client-side body stays untouched. t3 quotes the marker in history with an ordinary
# final turn: the detector must not flag it and no tools may be injected.
titlefix=1
cat > "$OUT/t1.json" <<'EOF'
{"model":"smoke-title","stream":true,"prompt_cache_key":"smoke-title-sess","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"title smoke A"}]}],"tools":[{"type":"function","name":"Read","parameters":{"type":"object","properties":{}}}]}
EOF
code=$(curl -s -o "$OUT/t1.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/t1.json")
echo "responses t1 -> HTTP $code"
[ "$code" = "200" ] || { echo "T1 HTTP NOT 200"; titlefix=0; }
cat > "$OUT/t2.json" <<'EOF'
{"model":"smoke-title","stream":true,"prompt_cache_key":"smoke-title-sess","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"title smoke A"}]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"a1"}]},{"type":"message","role":"user","content":[{"type":"input_text","text":"<system-reminder>Generate a session title for the conversation above, then respond with only the title.</system-reminder>"}]}]}
EOF
code=$(curl -s -o "$OUT/t2.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/t2.json")
echo "responses t2 -> HTTP $code"
[ "$code" = "200" ] || { echo "T2 HTTP NOT 200"; titlefix=0; }
trow=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent-title.json"
  trow=$(sed 's/},{/}\n{/g' "$OUT/recent-title.json" | grep '"titleRefresh":true' | head -1)
  [ -n "$trow" ] && break
  sleep 0.2
done
[ -n "$trow" ] || { echo "T2 [Title] BADGE ROW MISSING"; titlefix=0; }
tid=$(echo "$trow" | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
if [ -n "$tid" ]; then
  tup=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$tid&side=up")
  echo "$tup" | grep -q '"name":"Read"' || { echo "T2 PARENT TOOLS NOT SPLICED UPSTREAM"; titlefix=0; }
  tdown=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$tid&side=down")
  echo "$tdown" | grep -q '"tools"' && { echo "T2 CLIENT BODY MUST STAY TOOL-LESS"; titlefix=0; }
fi
curl -s --max-time 10 "http://127.0.0.1:18083/__logs/data" > "$OUT/titlelog.json"
grep -qE '\[titlefix\] #[0-9]+ title refresh restored 1 tools from parent #[0-9]+' "$OUT/titlelog.json" || { echo "T2 TITLEFIX LOG LINE MISSING"; titlefix=0; }
# t3 negative: the marker sits in history, the final user turn is ordinary talk.
cat > "$OUT/t3.json" <<'EOF'
{"model":"smoke-title-neg","stream":true,"input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"<system-reminder>Generate a session title for the conversation above, then respond with only the title.</system-reminder>"}]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Title: smoke"}]},{"type":"message","role":"user","content":[{"type":"input_text","text":"keep going"}]}]}
EOF
code=$(curl -s -o "$OUT/t3.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/responses" -H "Content-Type: application/json" --data-binary "@$OUT/t3.json")
echo "responses t3 -> HTTP $code"
[ "$code" = "200" ] || { echo "T3 HTTP NOT 200"; titlefix=0; }
t3row=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent-title.json"
  t3row=$(sed 's/},{/}\n{/g' "$OUT/recent-title.json" | grep '"model":"smoke-title-neg"' | head -1)
  [ -n "$t3row" ] && break
  sleep 0.2
done
[ -n "$t3row" ] || { echo "T3 ROW MISSING"; titlefix=0; }
echo "$t3row" | grep -q '"titleRefresh":false' || { echo "T3 FALSE POSITIVE TITLE BADGE"; titlefix=0; }
t3id=$(echo "$t3row" | grep -o '"id":[0-9]*' | head -1 | cut -d: -f2)
if [ -n "$t3id" ]; then
  t3up=$(curl -s --max-time 10 "http://127.0.0.1:18083/__flightreq?id=$t3id&side=up")
  echo "$t3up" | grep -q '"tools"' && { echo "T3 HISTORY QUOTE GOT TOOLS INJECTED"; titlefix=0; }
fi
[ "$titlefix" = 1 ] && echo "GROK TITLE REFRESH SMOKE PASS" || { echo "GROK TITLE REFRESH SMOKE FAIL"; exit 1; }

# --- Grok Build chat lane: built-ins pointed at a custom endpoint speak OpenAI Chat Completions. The
# chat lane reuses the Responses translation pipeline, so streaming clients get chat.completion.chunk
# frames (content, finish reason, optional usage chunk, then a [DONE] terminator) and non-streaming clients
# get one collected chat.completion JSON. The proxy serves no model list: GET /v1/models must be a plain
# 404 on both spellings (a served list would let a client see route-derived names and go stale on upgrades).
groklane=1
for p in /v1/models /models; do
  code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18084$p")
  echo "models $p -> HTTP $code"
  [ "$code" = "404" ] || { echo "MODELS $p NOT 404 (got $code) - the proxy must not advertise a model list"; groklane=0; }
done

cat > "$OUT/gc1.json" <<'EOF'
{"model":"smoke-noeff","stream":true,"stream_options":{"include_usage":true},"messages":[{"role":"user","content":"hello chat"}]}
EOF
code=$(curl -s -o "$OUT/gc1.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/chat/completions" -H "Content-Type: application/json" --data-binary "@$OUT/gc1.json")
echo "chat gc1 -> HTTP $code"
[ "$code" = "200" ] || { echo "CHAT STREAM HTTP NOT 200"; groklane=0; }
grep -qF '"object":"chat.completion.chunk"' "$OUT/gc1.resp" || { echo "CHAT STREAM NO CHUNK OBJECT"; groklane=0; }
grep -qF '"delta":{"content":"","role":"assistant"}' "$OUT/gc1.resp" || { echo "CHAT STREAM NO ROLE CHUNK"; groklane=0; }
[ "$(grep -oF '"content":"hello"' "$OUT/gc1.resp" | wc -l)" -eq 5 ] || { echo "CHAT STREAM TEXT CHUNKS WRONG"; groklane=0; }
grep -qF '"finish_reason":"stop"' "$OUT/gc1.resp" || { echo "CHAT STREAM FINISH REASON MISSING"; groklane=0; }
grep -qF '"usage":{' "$OUT/gc1.resp" || { echo "CHAT STREAM USAGE CHUNK MISSING"; groklane=0; }
grep -qF 'data: [DONE]' "$OUT/gc1.resp" || { echo "CHAT STREAM NO [DONE]"; groklane=0; }

# non-streaming client: one collected chat.completion JSON instead of the chunk stream
sed 's/"stream":true/"stream":false/' "$OUT/gc1.json" > "$OUT/gc2.json"
code=$(curl -s -o "$OUT/gc2.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/chat/completions" -H "Content-Type: application/json" --data-binary "@$OUT/gc2.json")
echo "chat gc2 -> HTTP $code"
[ "$code" = "200" ] || { echo "CHAT JSON HTTP NOT 200"; groklane=0; }
grep -qF '"object":"chat.completion"' "$OUT/gc2.resp" || { echo "CHAT JSON OBJECT MISSING"; groklane=0; }
grep -qF '"content":"hellohellohellohellohello"' "$OUT/gc2.resp" || { echo "CHAT JSON CONTENT WRONG"; groklane=0; }
grep -qF '"finish_reason":"stop"' "$OUT/gc2.resp" || { echo "CHAT JSON FINISH REASON MISSING"; groklane=0; }

# search-route chat: the web-search answer text must survive conversion (server_tool_use /
# web_search_tool_result blocks have no Chat representation and are dropped, not fatal)
cat > "$OUT/gc3.json" <<'EOF'
{"model":"smoke-rs","stream":true,"messages":[{"role":"user","content":"groky search"}]}
EOF
code=$(curl -s -o "$OUT/gc3.resp" -w "%{http_code}" --max-time 30 -X POST "http://127.0.0.1:18084/v1/chat/completions" -H "Content-Type: application/json" --data-binary "@$OUT/gc3.json")
echo "chat gc3 -> HTTP $code"
[ "$code" = "200" ] || { echo "CHAT SEARCH HTTP NOT 200"; groklane=0; }
grep -q 'Result 1: smoke summary' "$OUT/gc3.resp" || { echo "CHAT SEARCH ANSWER LOST"; groklane=0; }
grep -qF 'data: [DONE]' "$OUT/gc3.resp" || { echo "CHAT SEARCH NO [DONE]"; groklane=0; }

# the console flight row carries the chat translation badge value
gyes=""
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -s --max-time 10 "http://127.0.0.1:18083/__recentflights" > "$OUT/recent-chat.json"
  gyes=$(sed 's/},{/}\n{/g' "$OUT/recent-chat.json" | grep '"model":"smoke-noeff"' | grep '"translated":"chat"' | head -1)
  [ -n "$gyes" ] && break
  sleep 0.2
done
[ -n "$gyes" ] || { echo "CHAT FLIGHT MISSING translated=chat BADGE"; groklane=0; }
[ "$groklane" = 1 ] && echo "GROK CHAT LANE SMOKE PASS" || { echo "GROK CHAT LANE SMOKE FAIL"; exit 1; }

# --- Grok one-click setup: the served page carries one shared row (client dropdown + context-window and
# compact-threshold inputs) and the Grok panel's two-action dropdown plus the cache checkbox; the real exe
# bakes/serves the scripts. The bake contract: base is whitelisted and baked; ctx/compact are validated
# integers; action accepts only the literal restore (the select's __restore__ sentinel becomes
# action=restore); cache accepts only the literal 1. Legacy model/catalog/search/native parameters carried
# by old console URLs are ignored, not rejected. Script behavior itself is covered by the templates' Go
# tests and the fixtures below.
grokgui=1
grep -qF 'id="setupClient"' "$OUT/page.html" || { echo "SETUP CLIENT DROPDOWN MISSING in served page"; grokgui=0; }
grep -qF 'id="setupCtx"' "$OUT/page.html" || { echo "SHARED CONTEXT-WINDOW INPUT MISSING in served page"; grokgui=0; }
grep -qF 'id="setupCompact"' "$OUT/page.html" || { echo "SHARED COMPACT-THRESHOLD INPUT MISSING in served page"; grokgui=0; }
grep -qF 'const toolWindowDefaults = {codex:{ctx:262144,compact:95}, grok:{ctx:500000,compact:95}, claude:{ctx:262144,compact:95}};' "$OUT/page.html" || { echo "PER-TOOL WINDOW DEFAULTS MISSING in served page"; grokgui=0; }
grep -qF 'id="grokBox"' "$OUT/page.html" || { echo "GROK BOX MISSING in served page"; grokgui=0; }
grep -qF 'id="grokAction"' "$OUT/page.html" || { echo "GROK ACTION DROPDOWN MISSING in served page"; grokgui=0; }
grep -qF 'id="grokCache"' "$OUT/page.html" || { echo "GROK CACHE CHECKBOX MISSING in served page"; grokgui=0; }
grep -qF 'genGrokCmds' "$OUT/page.html" || { echo "GROK CMD JS MISSING in served page"; grokgui=0; }
# Exactly two actions per tool and no default-model choice anywhere: the same install option text appears in
# all three panels (option values are never translated), and no model dropdown id has survived.
# The console follows the OS language when program-settings.txt has no ui-lang (zh on the dev
# machine, en on ubuntu CI), so accept the option text in either language.
{ [ "$(grep -oF '写入代理配置（使用编程工具内置的模型名）' "$OUT/page.html" | wc -l)" -ge 3 ] || [ "$(grep -oF "Write proxy config (using the coding client's built-in model names)" "$OUT/page.html" | wc -l)" -ge 3 ]; } || { echo "TWO-ACTION INSTALL OPTION MISSING in served page"; grokgui=0; }
[ "$(grep -oF 'value="__restore__"' "$OUT/page.html" | wc -l)" -ge 3 ] || { echo "TWO-ACTION RESTORE OPTION MISSING in served page"; grokgui=0; }
grep -qF 'id="claudeModel"' "$OUT/page.html" && { echo "DEFAULT-MODEL DROPDOWN STILL PRESENT in served page"; grokgui=0; }
# The shared window inputs are emitted after the client dropdown and before the first tool panel (one row).
grep -n 'id="setupClient"' "$OUT/page.html" | head -1 | cut -d: -f1 > "$OUT/row.client"
grep -n 'id="setupCtx"' "$OUT/page.html" | head -1 | cut -d: -f1 > "$OUT/row.ctx"
grep -n 'id="setupCompact"' "$OUT/page.html" | head -1 | cut -d: -f1 > "$OUT/row.compact"
grep -n 'id="codexBox"' "$OUT/page.html" | head -1 | cut -d: -f1 > "$OUT/row.box"
[ "$(cat "$OUT/row.client")" -lt "$(cat "$OUT/row.ctx")" ] && [ "$(cat "$OUT/row.ctx")" -lt "$(cat "$OUT/row.compact")" ] && [ "$(cat "$OUT/row.compact")" -lt "$(cat "$OUT/row.box")" ] || { echo "SHARED WINDOW ROW NOT EMITTED BEFORE THE TOOL PANELS in served page"; grokgui=0; }
code=$(curl -s -o "$OUT/groksetup.ps1" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.ps1?base=http://127.0.0.1:18084/v1&ctx=131072&compact=90&model=fable&catalog=fable&search=fable-search%3Afable-search&native=grok-4.6,grok-4.5")
[ "$code" = "200" ] || { echo "GROKSETUP PS1 HTTP $code"; grokgui=0; }
grep -qF "\$BAKED_BASE_URL = 'http://127.0.0.1:18084/v1'" "$OUT/groksetup.ps1" || { echo "GROKSETUP PS1 BASE NOT BAKED"; grokgui=0; }
grep -qF "\$BAKED_CONTEXT_WINDOW = '131072'" "$OUT/groksetup.ps1" || { echo "GROKSETUP PS1 CTX NOT BAKED"; grokgui=0; }
grep -qF "\$BAKED_COMPACT_PERCENT = '90'" "$OUT/groksetup.ps1" || { echo "GROKSETUP PS1 COMPACT NOT BAKED"; grokgui=0; }
# The old model/catalog/search/native parameters must leave no trace in the served script (this version sets
# no default model).
grep -qF 'fable' "$OUT/groksetup.ps1" && { echo "GROKSETUP PS1 CARRIES A MODEL NAME"; grokgui=0; }
code=$(curl -s -o "$OUT/groksetup-install.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=http://127.0.0.1:18084/v1&ctx=131072&compact=90")
[ "$code" = "200" ] || { echo "GROKSETUP INSTALL SH HTTP $code"; grokgui=0; }
grep -qF "BAKED_BASE_URL='http://127.0.0.1:18084/v1'" "$OUT/groksetup-install.sh" || { echo "GROKSETUP SH BASE NOT BAKED"; grokgui=0; }
grep -qF "BAKED_CONTEXT_WINDOW='131072'" "$OUT/groksetup-install.sh" || { echo "GROKSETUP SH CTX NOT BAKED"; grokgui=0; }
grep -qF "BAKED_COMPACT_PERCENT='90'" "$OUT/groksetup-install.sh" || { echo "GROKSETUP SH COMPACT NOT BAKED"; grokgui=0; }
grep -q $'\r' "$OUT/groksetup-install.sh" && { echo "GROKSETUP SH CARRIES CR"; grokgui=0; }
# A quote-bearing model value from an old URL is ignored, not rejected (the install still works), and the
# window anchors stay empty so the script's own defaults apply.
code=$(curl -s -o "$OUT/groksetup-old.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=http://127.0.0.1:18084/v1&model=x%27y&native=grok-4.6,grok-4.5")
[ "$code" = "200" ] || { echo "GROKSETUP OLD-PARAMS COMPAT NOT 200 (got $code)"; grokgui=0; }
grep -qF "x'y" "$OUT/groksetup-old.sh" && { echo "GROKSETUP OLD MODEL VALUE WAS BAKED"; grokgui=0; }
grep -qF "BAKED_CONTEXT_WINDOW=''" "$OUT/groksetup-old.sh" || { echo "GROKSETUP OLD-PARAMS RUN LOST THE EMPTY CTX ANCHOR"; grokgui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=javascript:x")
[ "$code" = "400" ] || { echo "GROKSETUP BAD-BASE NOT 400 (got $code)"; grokgui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?ctx=abc")
[ "$code" = "400" ] || { echo "GROKSETUP BAD-CTX NOT 400 (got $code)"; grokgui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?action=keep")
[ "$code" = "400" ] || { echo "GROKSETUP BAD-ACTION NOT 400 (got $code)"; grokgui=0; }
# The cache-friendly checkbox bakes cache=1 (on) or cache=0 (unchecked: undo the edit); any other value is rejected.
code=$(curl -s -o "$OUT/groksetup-cache.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=http://127.0.0.1:18084/v1&ctx=131072&compact=90&cache=1")
[ "$code" = "200" ] || { echo "GROKSETUP CACHE BAKE HTTP $code"; grokgui=0; }
grep -qF "BAKED_CACHE_FRIENDLY='1'" "$OUT/groksetup-cache.sh" || { echo "GROKSETUP CACHE NOT BAKED"; grokgui=0; }
code=$(curl -s -o "$OUT/groksetup-cacheoff.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=http://127.0.0.1:18084/v1&ctx=131072&compact=90&cache=0")
[ "$code" = "200" ] || { echo "GROKSETUP CACHE-OFF BAKE HTTP $code"; grokgui=0; }
grep -qF "BAKED_CACHE_FRIENDLY='0'" "$OUT/groksetup-cacheoff.sh" || { echo "GROKSETUP CACHE-OFF NOT BAKED"; grokgui=0; }
grep -qF 'Removed [compaction.pruning] (cache-friendly off' "$OUT/groksetup-cacheoff.sh" || { echo "GROKSETUP CACHE-OFF SCRIPT LACKS THE REMOVAL BRANCH"; grokgui=0; }
grep -qF "'&cache=' + (document.getElementById('grokCache').checked ? '1' : '0')" "$OUT/page.html" || { echo "GROK CACHE TOGGLE NO LONGER SENDS 0/1"; grokgui=0; }
grep -qF "BAKED_CONTEXT_WINDOW='131072'" "$OUT/groksetup-cache.sh" || { echo "GROKSETUP CACHE VARIANT LOST THE WINDOW"; grokgui=0; }
# The cache-friendly branch must carry the pruning.retained edit (the title_refresh rewrite was
# removed in 1.5.0: the proxy now restores the parent chain's tools on the refresh instead).
grep -qF "out_add '[compaction.pruning]'" "$OUT/groksetup-cache.sh" || { echo "GROKSETUP CACHE PRUNING EDIT MISSING"; grokgui=0; }
grep -qF "title_refresh" "$OUT/groksetup-cache.sh" && { echo "GROKSETUP CACHE STILL CARRIES TITLE REFRESH EDIT"; grokgui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?base=http://127.0.0.1:18084/v1&cache=2")
[ "$code" = "400" ] || { echo "GROKSETUP BAD-CACHE NOT 400 (got $code)"; grokgui=0; }
# The restore action bakes verbatim into BAKED_ACTION (the page turns the select's __restore__ sentinel into
# action=restore, so the handler never sees the sentinel).
code=$(curl -s -o "$OUT/groksetup-restore.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.sh?action=restore")
[ "$code" = "200" ] || { echo "GROKSETUP RESTORE HTTP $code"; grokgui=0; }
grep -qF "BAKED_ACTION='restore'" "$OUT/groksetup-restore.sh" || { echo "GROKSETUP RESTORE ACTION NOT BAKED"; grokgui=0; }
code=$(curl -s -o "$OUT/groksetup-restore.ps1" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__groksetup.ps1?action=restore")
[ "$code" = "200" ] || { echo "GROKSETUP RESTORE PS1 HTTP $code"; grokgui=0; }
grep -qF "\$BAKED_ACTION = 'restore'" "$OUT/groksetup-restore.ps1" || { echo "GROKSETUP RESTORE PS1 ACTION NOT BAKED"; grokgui=0; }
[ "$grokgui" = 1 ] && echo "GROK SETUP UI SMOKE PASS" || { echo "GROK SETUP UI SMOKE FAIL"; exit 1; }

# --- Grok setup script fixture: the TOML scanner must not mistake headers quoted inside a multi-line string or
# an array for real sections (the fixture hides [model.fake]/[models] in a string and a `]` in an array
# comment); the address+window install fetched from the real exe must write [endpoints] xai_api_base_url (never
# models_base_url: its presence empties Grok's built-in model catalog), [features] remote_fetch = false,
# [session] auto_compact_threshold_percent and a [model."<id>"] context_window for every built-in model id the
# planted `grok models` stub lists; the one-time cleanup of a v1 install must remove the [model.<id>] sections
# and [models] default/web_search values the old manifest lists (a value the pre-install backup also had is
# restored; the user's own unquoted [model.grok-4.6] stays), then empty the manifest so later reruns never
# touch user content under those names; a rerun stays idempotent; an enumeration failure still writes the
# session threshold and skips only the per-model windows; and the restore action brings the backup bytes back.
# The file is rewritten as a whole (UTF-8 no BOM, LF), so content survives, not bytes.
grokscript=1
GH="$OUT/grokh"
GROK_RC_HOME="$OUT/grokshome"
rm -rf "$GH" "$GROK_RC_HOME"; mkdir -p "$GH" "$OUT/grokbin" "$GROK_RC_HOME"
cat > "$GH/config.toml" <<'EOF'
# user-level settings kept across setups
[endpoints]
xai_base_url = "https://api.x.ai/v1"
models_base_url = "http://stale-endpoint.invalid/v1"

[models]
default = "fable"
default_reasoning_effort = "high"
web_search = "fable-search"

[model.old]
model = "old"
base_url = "http://example.invalid/v1"
api_key = "sk-user"
context_window = 100000

[ui]
theme = "dark"

[extra]
note = """
[model.fake]
[models]
default = "inside-string"
"""
list = [
  "a",   # a comment with a ] bracket and a [ bracket
  "b",
]

[model.fable]
model = "stale-fable"
base_url = "http://stale.invalid"

[model."grok-4.6"]
base_url = "http://stale-builtin.invalid/v1"
api_key = "sk-stale"

# user content: an UNQUOTED dotted key is a nested table in TOML (model.grok-4."6"),
# not the literal "grok-4.6" key, so the script must keep it
[model.grok-4.6]
model = "old"
base_url = "http://user-manual.invalid/v1"
api_key = "sk-user-manual"
EOF
cp "$GH/config.toml" "$OUT/grok-orig.toml"
# Simulate a v1 install: its manifest lists the ids it managed, and the backup (taken before that install) had
# the user's own default model, which must come back on cleanup.
mkdir -p "$GH/backup-proxy429"
printf '[models]\ndefault = "grok-4.6"\n' > "$GH/backup-proxy429/config.toml"
cp "$GH/backup-proxy429/config.toml" "$OUT/grok-backup-orig.toml"
printf 'original_config_existed=1\nmanaged_models=fable,fable-search,grok-4.6\n' > "$GH/backup-proxy429/manifest.txt"
# A `grok models` stub so the per-model context_window writes are deterministic (one bare PATH entry works on
# every platform; the script only ever runs `grok models`).
cat > "$OUT/grokbin/grok" <<'EOF'
#!/bin/sh
printf '  * grok-4.6 (default)\n  - grok-4.5\n'
EOF
chmod +x "$OUT/grokbin/grok" 2>/dev/null || true
GROKBIN=$(cd "$OUT/grokbin" && pwd)
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GH" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-install.sh" >"$OUT/grok-install.log" 2>&1 || { echo "GROK SCRIPT INSTALL FAILED"; tail -5 "$OUT/grok-install.log"; grokscript=0; }
cfg="$GH/config.toml"
# Address-only install: xai_api_base_url points at the proxy, the fixture's stale models_base_url is
# deleted (its presence empties Grok's built-in model catalog), the user's other endpoint keys survive
grep -qF 'models_base_url' "$cfg" && { echo "GROK SCRIPT: models_base_url written or kept (empties the model picker)"; grokscript=0; }
grep -qF 'xai_api_base_url = "http://127.0.0.1:18084/v1"' "$cfg" || { echo "GROK SCRIPT: [endpoints] xai_api_base_url not written (chat lane and built-in web search target)"; grokscript=0; }
grep -qF 'xai_base_url = "https://api.x.ai/v1"' "$cfg" || { echo "GROK SCRIPT: [endpoints] user key lost"; grokscript=0; }
grep -qF 'stale-endpoint.invalid' "$cfg" && { echo "GROK SCRIPT: stale models_base_url survived"; grokscript=0; }
# remote_fetch = false keeps the client's built-in catalog (the proxy serves no model list)
grep -qF '[features]' "$cfg" || { echo "GROK SCRIPT: [features] table missing"; grokscript=0; }
grep -qF 'remote_fetch = false' "$cfg" || { echo "GROK SCRIPT: remote_fetch = false missing"; grokscript=0; }
# v1 cleanup: managed sections gone (the stale quoted override is rewritten as the fresh window table), the
# backed-up default restored, web_search gone (the backup had none)
grep -qF 'stale-fable' "$cfg" && { echo "GROK SCRIPT: stale managed section survived"; grokscript=0; }
grep -qF 'stale-builtin' "$cfg" && { echo "GROK SCRIPT: stale quoted built-in override survived"; grokscript=0; }
grep -qF 'sk-stale' "$cfg" && { echo "GROK SCRIPT: stale quoted built-in api_key survived"; grokscript=0; }
[ "$(grep -cF '[model.fable]' "$cfg")" = 0 ] || { echo "GROK SCRIPT: managed [model.fable] survived"; grokscript=0; }
grep -qF 'default = "grok-4.6"' "$cfg" || { echo "GROK SCRIPT: pre-install default not restored"; grokscript=0; }
grep -qF 'default = "fable"' "$cfg" && { echo "GROK SCRIPT: managed default survived"; grokscript=0; }
grep -qF 'web_search' "$cfg" && { echo "GROK SCRIPT: managed web_search survived"; grokscript=0; }
grep -qF 'default_reasoning_effort = "high"' "$cfg" || { echo "GROK SCRIPT: default_reasoning_effort lost"; grokscript=0; }
# The current install writes no model entries beyond the window tables
grep -qF 'reasoning_efforts' "$cfg" && { echo "GROK SCRIPT: current script wrote model entries"; grokscript=0; }
# Shared window settings: one session-wide compact threshold plus a context_window for every enumerated id
[ "$(grep -cF '[session]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: [session] table missing or duplicated"; grokscript=0; }
[ "$(grep -cF 'auto_compact_threshold_percent = 90' "$cfg")" = 1 ] || { echo "GROK SCRIPT: session compact threshold not written"; grokscript=0; }
[ "$(grep -cF 'context_window = 131072' "$cfg")" = 2 ] || { echo "GROK SCRIPT: per-model context_window not written for both stub ids"; grokscript=0; }
[ "$(grep -cF '[model."grok-4.6"]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: quoted [model.grok-4.6] window table missing or duplicated"; grokscript=0; }
[ "$(grep -cF '[model."grok-4.5"]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: quoted [model.grok-4.5] window table missing"; grokscript=0; }
grep -qF 'context_window = 131072 on 2 built-in models' "$OUT/grok-install.log" || { echo "GROK SCRIPT: install report missing the applied-window line"; grokscript=0; }
grep -qF 'Could not list Grok' "$OUT/grok-install.log" && { echo "GROK SCRIPT: enumeration warning despite the planted stub"; grokscript=0; }
# User content survives untouched (the unquoted dotted table is a nested table, not the literal model id)
grep -qF 'sk-user-manual' "$cfg" || { echo "GROK SCRIPT: user's unquoted dotted table was replaced"; grokscript=0; }
[ "$(grep -cF '[model.grok-4.6]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: user's unquoted dotted table lost"; grokscript=0; }
grep -qF '[model.old]' "$cfg" && grep -qF 'theme = "dark"' "$cfg" || { echo "GROK SCRIPT: user tables lost"; grokscript=0; }
[ "$(grep -cF '[model.fake]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: header inside multi-line string was treated as a section"; grokscript=0; }
grep -qF 'default = "inside-string"' "$cfg" || { echo "GROK SCRIPT: multi-line string content lost"; grokscript=0; }
grep -qF '# a comment with a ] bracket and a [ bracket' "$cfg" || { echo "GROK SCRIPT: array comment lost"; grokscript=0; }
grep -q $'\r' "$cfg" && { echo "GROK SCRIPT: output carries CR"; grokscript=0; }
[ -f "$GH/backup-proxy429/config.toml" ] || { echo "GROK SCRIPT: backup missing"; grokscript=0; }
# The manifest is emptied on purpose: a stale id set would later delete a [model.<id>] section the user
# creates by hand under a name the old script used to manage.
grep -qxF 'managed_models=' "$GH/backup-proxy429/manifest.txt" || { echo "GROK SCRIPT: manifest not emptied after cleanup"; grokscript=0; }
# Idempotent rerun: no duplicates, user content still there (the emptied manifest must not remove the user's
# unquoted [model.grok-4.6], and the window tables are rewritten in place).
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GH" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-install.sh" >"$OUT/grok-install2.log" 2>&1 || { echo "GROK SCRIPT RERUN FAILED"; tail -5 "$OUT/grok-install2.log"; grokscript=0; }
[ "$(grep -cF '[model."grok-4.6"]' "$cfg")" = 1 ] && [ "$(grep -cF '[model."grok-4.5"]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: window tables duplicated on rerun"; grokscript=0; }
[ "$(grep -cF '[model.grok-4.6]' "$cfg")" = 1 ] && [ "$(grep -cF '[model.fake]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: rerun not idempotent"; grokscript=0; }
[ "$(grep -cF 'context_window = 131072' "$cfg")" = 2 ] || { echo "GROK SCRIPT: window values duplicated or lost on rerun"; grokscript=0; }
[ "$(grep -cF '[session]' "$cfg")" = 1 ] && [ "$(grep -cF 'auto_compact_threshold_percent = 90' "$cfg")" = 1 ] || { echo "GROK SCRIPT: session table duplicated on rerun"; grokscript=0; }
[ "$(grep -cF 'models_base_url' "$cfg")" = 0 ] || { echo "GROK SCRIPT: models_base_url reappeared on rerun"; grokscript=0; }
[ "$(grep -cF 'xai_api_base_url = ' "$cfg")" = 1 ] || { echo "GROK SCRIPT: xai_api_base_url duplicated on rerun"; grokscript=0; }
[ "$(grep -cF '[features]' "$cfg")" = 1 ] || { echo "GROK SCRIPT: [features] duplicated on rerun"; grokscript=0; }
grep -qxF 'managed_models=' "$GH/backup-proxy429/manifest.txt" || { echo "GROK SCRIPT: manifest changed on rerun"; grokscript=0; }
grep -qF 'sk-user-manual' "$cfg" || { echo "GROK SCRIPT: user's unquoted dotted table lost on rerun"; grokscript=0; }
# Auto-review prompt type: [auto_mode] prompt_type = "bare_instructions" in config.toml (never in shell rc),
# written regardless of cache-friendly and idempotent across reruns.
grep -qF '[auto_mode]' "$cfg" || { echo "GROK SCRIPT: [auto_mode] table missing"; grokscript=0; }
grep -qF 'prompt_type = "bare_instructions"' "$cfg" || { echo "GROK SCRIPT: bare_instructions prompt_type missing"; grokscript=0; }
[ "$(grep -cF 'prompt_type =' "$cfg")" = 1 ] || { echo "GROK SCRIPT: prompt_type not single/idempotent"; grokscript=0; }
[ ! -f "$GH/backup-proxy429/auto-review-prompt-type" ] || { echo "GROK SCRIPT: install wrote legacy prompt-type env marker"; grokscript=0; }

# Enumeration failure: `grok models` missing from PATH must not abort the install; only the per-model windows
# are skipped (the session-wide threshold is still written) and the warning names the reason.
GD="$OUT/grokh-noenum"
rm -rf "$GD"; mkdir -p "$GD"
printf '[ui]\ntheme = "dark"\n' > "$GD/config.toml"
PATH="/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GD" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-install.sh" >"$OUT/grok-noenum.log" 2>&1 || { echo "GROK SCRIPT NO-ENUM INSTALL FAILED"; tail -5 "$OUT/grok-noenum.log"; grokscript=0; }
grep -qF "Could not list Grok's built-in models" "$OUT/grok-noenum.log" || { echo "GROK SCRIPT: enumeration-failure warning missing"; grokscript=0; }
[ "$(grep -cF 'auto_compact_threshold_percent = 90' "$GD/config.toml")" = 1 ] || { echo "GROK SCRIPT: session threshold not written on enumeration failure"; grokscript=0; }
grep -qF 'context_window = ' "$GD/config.toml" && { echo "GROK SCRIPT: per-model window written without enumeration"; grokscript=0; }
grep -qF 'theme = "dark"' "$GD/config.toml" || { echo "GROK SCRIPT: user content lost on enumeration failure"; grokscript=0; }

# Cache-friendly variant: cache=1 rewrites the existing retained key in place, keeps the table's other keys,
# writes the window settings, and an idempotent rerun leaves exactly one table and one key.
GC="$OUT/grokh-cache"
rm -rf "$GC"; mkdir -p "$GC"
printf '[models]\ndefault = "old"\n\n[compaction.pruning]\nenabled = true\nretained = "every_prompt"\n' > "$GC/config.toml"
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GC" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-cache.sh" >"$OUT/grok-cache-install.log" 2>&1 || { echo "GROK SCRIPT CACHE INSTALL FAILED"; tail -5 "$OUT/grok-cache-install.log"; grokscript=0; }
grep -qF 'retained = "after_request"' "$GC/config.toml" || { echo "GROK SCRIPT: cache option did not rewrite retained"; grokscript=0; }
grep -qF 'enabled = true' "$GC/config.toml" || { echo "GROK SCRIPT: cache option dropped sibling keys"; grokscript=0; }
grep -qF 'every_prompt' "$GC/config.toml" && { echo "GROK SCRIPT: old retained value survived"; grokscript=0; }
[ "$(grep -cF 'auto_compact_threshold_percent = 90' "$GC/config.toml")" = 1 ] || { echo "GROK SCRIPT: cache variant lost the session threshold"; grokscript=0; }
[ "$(grep -cF 'context_window = 131072' "$GC/config.toml")" = 2 ] || { echo "GROK SCRIPT: cache variant lost the per-model windows"; grokscript=0; }
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GC" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-cache.sh" >"$OUT/grok-cache-install2.log" 2>&1 || { echo "GROK SCRIPT CACHE RERUN FAILED"; tail -5 "$OUT/grok-cache-install2.log"; grokscript=0; }
[ "$(grep -cF '[compaction.pruning]' "$GC/config.toml")" = 1 ] && [ "$(grep -cF 'retained = "after_request"' "$GC/config.toml")" = 1 ] || { echo "GROK SCRIPT: cache edit not idempotent"; grokscript=0; }
[ "$(grep -cF 'context_window = 131072' "$GC/config.toml")" = 2 ] || { echo "GROK SCRIPT: cache rerun changed the window tables"; grokscript=0; }
# Unchecking (cache=0) removes the retained the checked run wrote: the table stays for its other keys.
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GC" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-cacheoff.sh" >"$OUT/grok-cacheoff.log" 2>&1 || { echo "GROK SCRIPT CACHE-OFF RUN FAILED"; tail -5 "$OUT/grok-cacheoff.log"; grokscript=0; }
grep -qF 'retained = "after_request"' "$GC/config.toml" && { echo "GROK SCRIPT: cache=0 left the retained behind"; grokscript=0; }
[ "$(grep -cF 'enabled = true' "$GC/config.toml")" = 1 ] || { echo "GROK SCRIPT: cache=0 dropped the table's other keys"; grokscript=0; }
grep -qF 'cache-friendly off' "$OUT/grok-cacheoff.log" || { echo "GROK SCRIPT: cache=0 did not report the removal"; grokscript=0; }
grep -qF 'prompt_type = "bare_instructions"' "$GC/config.toml" || { echo "GROK SCRIPT: cache=0 variant did not write bare_instructions prompt_type"; grokscript=0; }
# A pruning-only table disappears with its header (no empty table left behind).
GO="$OUT/grokh-cacheoff"; rm -rf "$GO"; mkdir -p "$GO"
printf '[features]\nremote_fetch = false\n' > "$GO/config.toml"
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GO" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-cache.sh" >"$OUT/grok-cacheon.log" 2>&1 || { echo "GROK SCRIPT CACHE ON (pruning-only) FAILED"; tail -5 "$OUT/grok-cacheon.log"; grokscript=0; }
PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GO" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-cacheoff.sh" >"$OUT/grok-cacheoff2.log" 2>&1 || { echo "GROK SCRIPT CACHE OFF (pruning-only) FAILED"; tail -5 "$OUT/grok-cacheoff2.log"; grokscript=0; }
grep -qF '[compaction.pruning]' "$GO/config.toml" && { echo "GROK SCRIPT: cache=0 left an empty pruning table"; grokscript=0; }
grep -qF 'remote_fetch = false' "$GO/config.toml" || { echo "GROK SCRIPT: cache=0 lost the features table"; grokscript=0; }

# The restore action (piped stdin answers the confirmation - no pty in CI) brings the backup bytes back and
# removes the backup directory.
printf 'y\n' | PATH="$GROKBIN:/usr/local/bin:/usr/bin:/bin" HOME="$GROK_RC_HOME" SHELL=/bin/bash GROK_HOME="$GH" XAI_API_KEY=proxy429 "$SHBIN" "$OUT/groksetup-restore.sh" >"$OUT/grok-restore.log" 2>&1 || { echo "GROK SCRIPT RESTORE FAILED"; tail -5 "$OUT/grok-restore.log"; grokscript=0; }
cmp -s "$OUT/grok-backup-orig.toml" "$GH/config.toml" || { echo "GROK SCRIPT: restore did not bring back the backup config bytes"; grokscript=0; }
[ -d "$GH/backup-proxy429" ] && { echo "GROK SCRIPT: restore left the backup directory"; grokscript=0; }
grep -qF 'config.toml restored' "$OUT/grok-restore.log" || { echo "GROK SCRIPT: restore did not report the config restore"; grokscript=0; }
grep -qF 'auto_mode' "$cfg" && { echo "GROK SCRIPT: restore left [auto_mode] in restored config"; grokscript=0; }
grep -qF 'bare_instructions' "$cfg" && { echo "GROK SCRIPT: restore left prompt_type in restored config"; grokscript=0; }
[ "$grokscript" = 1 ] && echo "GROK SETUP SCRIPT SMOKE PASS" || { echo "GROK SETUP SCRIPT SMOKE FAIL"; exit 1; }

# --- Claude Code one-click setup: the served page carries the shared window row and the Claude panel's
# two-action dropdown; the real exe bakes/serves both script endpoints (base/ctx/compact baked; legacy model
# parameters dropped; only the literal restore action accepted). Script behavior is covered further below.
claudegui=1
grep -qF 'id="claudeBox"' "$OUT/page.html" || { echo "CLAUDE BOX MISSING in served page"; claudegui=0; }
grep -qF 'id="claudeAction"' "$OUT/page.html" || { echo "CLAUDE ACTION DROPDOWN MISSING in served page"; claudegui=0; }
grep -qF 'genClaudeCmds' "$OUT/page.html" || { echo "CLAUDE CMD JS MISSING in served page"; claudegui=0; }
grep -qF "const addr = String(c.listen || '').trim();" "$OUT/page.html" || { echo "CLAUDE PANEL NOT READING listen"; claudegui=0; }
code=$(curl -s -o "$OUT/claudesetup.ps1" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.ps1?base=http://127.0.0.1:18083&ctx=131072&compact=90&model=fable")
[ "$code" = "200" ] || { echo "CLAUDESETUP PS1 HTTP $code"; claudegui=0; }
grep -qF "\$BAKED_BASE_URL = 'http://127.0.0.1:18083'" "$OUT/claudesetup.ps1" || { echo "CLAUDESETUP PS1 BASE NOT BAKED"; claudegui=0; }
grep -qF "\$BAKED_CONTEXT_WINDOW = '131072'" "$OUT/claudesetup.ps1" || { echo "CLAUDESETUP PS1 CTX NOT BAKED"; claudegui=0; }
grep -qF "\$BAKED_COMPACT_PERCENT = '90'" "$OUT/claudesetup.ps1" || { echo "CLAUDESETUP PS1 COMPACT NOT BAKED"; claudegui=0; }
grep -qF 'fable' "$OUT/claudesetup.ps1" && { echo "CLAUDESETUP PS1 MODEL PARAMETER WAS BAKED"; claudegui=0; }
code=$(curl -s -o "$OUT/claudesetup.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.sh?base=http://127.0.0.1:18083&ctx=131072&compact=90")
[ "$code" = "200" ] || { echo "CLAUDESETUP SH HTTP $code"; claudegui=0; }
grep -qF "BAKED_BASE_URL='http://127.0.0.1:18083'" "$OUT/claudesetup.sh" || { echo "CLAUDESETUP SH BASE NOT BAKED"; claudegui=0; }
grep -qF "BAKED_CONTEXT_WINDOW='131072'" "$OUT/claudesetup.sh" || { echo "CLAUDESETUP SH CTX NOT BAKED"; claudegui=0; }
grep -qF "BAKED_COMPACT_PERCENT='90'" "$OUT/claudesetup.sh" || { echo "CLAUDESETUP SH COMPACT NOT BAKED"; claudegui=0; }
grep -q $'\r' "$OUT/claudesetup.sh" && { echo "CLAUDESETUP SH CARRIES CR"; claudegui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.sh?base=http://127.0.0.1:18083&model=x%27y")
[ "$code" = "200" ] || { echo "CLAUDESETUP OLD-MODEL COMPAT NOT 200 (got $code)"; claudegui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.sh?ctx=abc")
[ "$code" = "400" ] || { echo "CLAUDESETUP BAD-CTX NOT 400 (got $code)"; claudegui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.ps1?base=javascript:x")
[ "$code" = "400" ] || { echo "CLAUDESETUP PS1 BAD-BASE NOT 400 (got $code)"; claudegui=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.ps1?action=keep")
[ "$code" = "400" ] || { echo "CLAUDESETUP BAD-ACTION NOT 400 (got $code)"; claudegui=0; }
code=$(curl -s -o "$OUT/claudesetup-restore.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.sh?action=restore")
[ "$code" = "200" ] || { echo "CLAUDESETUP RESTORE HTTP $code"; claudegui=0; }
grep -qF "BAKED_ACTION='restore'" "$OUT/claudesetup-restore.sh" || { echo "CLAUDESETUP RESTORE ACTION NOT BAKED"; claudegui=0; }
[ "$claudegui" = 1 ] && echo "CLAUDE SETUP UI SMOKE PASS" || { echo "CLAUDE SETUP UI SMOKE FAIL"; exit 1; }

# Functional sh run: isolated HOME (no CLAUDE_CONFIG_DIR so the backup stays under it), SHELL=zsh so the block
# must land in .zshrc; install writes the marked block (base, token and the shared window value) and the
# rc-v1 manifest; a rerun with a new window stays idempotent; and the restore action (piped stdin answers the
# confirmation - no pty in CI) removes the block, keeps unrelated lines, and deletes the backup directory. A
# symlinked rc file is also exercised where the environment supports real symlinks.
claudescript=1
CH="$OUT/claudehome"
rm -rf "$CH"; mkdir -p "$CH"
printf '# user shell settings\nalias ll="ls -l"\n' > "$CH/.zshrc"
( unset CLAUDE_CONFIG_DIR ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_MODEL; HOME="$CH" SHELL=/bin/zsh "$SHBIN" "$OUT/claudesetup.sh" >"$OUT/claude-install.log" 2>&1 ) || { echo "CLAUDE SCRIPT INSTALL FAILED"; tail -5 "$OUT/claude-install.log"; claudescript=0; }
grep -qF "export ANTHROPIC_BASE_URL='http://127.0.0.1:18083'" "$CH/.zshrc" || { echo "CLAUDE SCRIPT: base export missing"; claudescript=0; }
grep -qF "export ANTHROPIC_AUTH_TOKEN='proxy429'" "$CH/.zshrc" || { echo "CLAUDE SCRIPT: token placeholder missing"; claudescript=0; }
grep -qF "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='117964'" "$CH/.zshrc" || { echo "CLAUDE SCRIPT: window export missing (floor(131072*90/100))"; claudescript=0; }
grep -qF 'export ANTHROPIC_MODEL' "$CH/.zshrc" && { echo "CLAUDE SCRIPT: model export written (the client keeps its built-in names)"; claudescript=0; }
grep -qF 'alias ll="ls -l"' "$CH/.zshrc" || { echo "CLAUDE SCRIPT: user rc lines lost"; claudescript=0; }
grep -qF 'format=rc-v1' "$CH/.claude/backup-proxy429/manifest.txt" || { echo "CLAUDE SCRIPT: manifest missing"; claudescript=0; }
grep -qF "rc_file=$CH/.zshrc" "$CH/.claude/backup-proxy429/manifest.txt" || { echo "CLAUDE SCRIPT: manifest rc_file wrong"; claudescript=0; }
grep -qF 'CLAUDE_CODE_AUTO_COMPACT_WINDOW=117964' "$OUT/claude-install.log" || { echo "CLAUDE SCRIPT: install summary lost the window value"; claudescript=0; }
# Rerun with a new window: the block is rewritten (not duplicated) and the window value follows.
code=$(curl -s -o "$OUT/claudesetup-window.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__claudesetup.sh?base=http://127.0.0.1:18083&ctx=200000&compact=85")
[ "$code" = "200" ] || { echo "CLAUDESETUP WINDOW RERUN HTTP $code"; claudescript=0; }
( unset CLAUDE_CONFIG_DIR ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_MODEL; HOME="$CH" SHELL=/bin/zsh "$SHBIN" "$OUT/claudesetup-window.sh" >"$OUT/claude-install2.log" 2>&1 ) || { echo "CLAUDE SCRIPT RERUN FAILED"; tail -5 "$OUT/claude-install2.log"; claudescript=0; }
[ "$(grep -cF '# >>> proxy429 claude code setup >>>' "$CH/.zshrc")" = 1 ] || { echo "CLAUDE SCRIPT: rerun duplicated the block"; claudescript=0; }
[ "$(grep -cF "export ANTHROPIC_BASE_URL=" "$CH/.zshrc")" = 1 ] || { echo "CLAUDE SCRIPT: rerun duplicated the exports"; claudescript=0; }
grep -qF "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='170000'" "$CH/.zshrc" || { echo "CLAUDE SCRIPT: rerun did not refresh the window value (floor(200000*85/100))"; claudescript=0; }
grep -qF "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='117964'" "$CH/.zshrc" && { echo "CLAUDE SCRIPT: rerun left the old window value"; claudescript=0; }
printf 'y\n' | ( unset CLAUDE_CONFIG_DIR ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_MODEL; HOME="$CH" SHELL=/bin/zsh "$SHBIN" "$OUT/claudesetup-restore.sh" >"$OUT/claude-restore.log" 2>&1 ) || { echo "CLAUDE SCRIPT RESTORE FAILED"; tail -5 "$OUT/claude-restore.log"; claudescript=0; }
grep -qF '# >>> proxy429 claude code setup >>>' "$CH/.zshrc" && { echo "CLAUDE SCRIPT: restore left the block"; claudescript=0; }
grep -qF 'alias ll="ls -l"' "$CH/.zshrc" || { echo "CLAUDE SCRIPT: restore lost user rc lines"; claudescript=0; }
[ -d "$CH/.claude/backup-proxy429" ] && { echo "CLAUDE SCRIPT: restore left the backup directory"; claudescript=0; }
# Dotfiles managers keep ~/.zshrc as a symlink: the block must land in the target file and the link must
# survive (a plain rename over the link would replace it with a regular file).
SY="$OUT/claudehome-sym"
rm -rf "$SY"; mkdir -p "$SY/dotfiles"
printf '# dotfiles rc\n' > "$SY/dotfiles/zshrc"
ln -s dotfiles/zshrc "$SY/.zshrc" 2>/dev/null # relative target, the shape dotfiles managers use
if [ -L "$SY/.zshrc" ]; then
  ( unset CLAUDE_CONFIG_DIR ANTHROPIC_BASE_URL ANTHROPIC_AUTH_TOKEN ANTHROPIC_MODEL; HOME="$SY" SHELL=/bin/zsh "$SHBIN" "$OUT/claudesetup.sh" >"$OUT/claude-sym.log" 2>&1 ) || { echo "CLAUDE SCRIPT SYMLINK INSTALL FAILED"; tail -5 "$OUT/claude-sym.log"; claudescript=0; }
  [ -L "$SY/.zshrc" ] || { echo "CLAUDE SCRIPT: install replaced the symlink with a regular file"; claudescript=0; }
  grep -qF "export ANTHROPIC_BASE_URL='http://127.0.0.1:18083'" "$SY/dotfiles/zshrc" || { echo "CLAUDE SCRIPT: block not written through the symlink target"; claudescript=0; }
else
  echo "CLAUDE SCRIPT: symlink test skipped (no native symlink support here)"
fi
[ "$claudescript" = 1 ] && echo "CLAUDE SETUP SCRIPT SMOKE PASS" || { echo "CLAUDE SETUP SCRIPT SMOKE FAIL"; exit 1; }

# --- Codex one-click setup: the served page carries the shared window row and the Codex panel's two-action
# dropdown (no default-model chooser, no keep/pin sentinels); both endpoints bake base/ctx/compact, ignore
# legacy model/catalog parameters and bake only the literal restore action. A functional sh run in an isolated
# CODEX_HOME covers the fresh-rebuild install (permission/trust settings survive; the provider wiring,
# model_context_window, model_auto_compact_token_limit, web_search = "live", the provider capability
# supports_standalone_web_search = true and [features] standalone_web_search = true are written; NO model name, model pin or model catalog is ever
# written - 严禁把模型名字显式写到编程工具的配置里), the window refresh on rerun (config.toml.prev
# snapshot), user catalogs (models.json, proxy429-models.json) left byte-exact through install/rerun/restore,
# a legacy script-owned catalog deleted on rerun, the interactive menu's option 1 (BOM and inline-comment
# parsing included), and restore back to the original bytes.
codexset=1
grep -qF 'id="codexAction"' "$OUT/page.html" || { echo "CODEX ACTION DROPDOWN MISSING in served page"; codexset=0; }
grep -qF 'id="codexBox"' "$OUT/page.html" || { echo "CODEX BOX LOST from served page"; codexset=0; }
# Language-independent: no keep/pin sentinel survives in the page, and no model is ever appended to a command.
grep -qF 'value="__keep__"' "$OUT/page.html" && { echo "CODEX KEEP SENTINEL STILL PRESENT in served page"; codexset=0; }
grep -qF "model=" "$OUT/page.html" && { echo "CODEX MODEL QUERY STILL GENERATED in served page"; codexset=0; }
grep -qF "document.getElementById('codexCtx').disabled" "$OUT/page.html" && { echo "CODEX CTX DISABLE LOGIC STILL PRESENT in served page"; codexset=0; }
code=$(curl -s -o "$OUT/codexsetup-install.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?base=http://127.0.0.1:18083/v1&ctx=131072&compact=90&model=fable&catalog=gpt-5-codex,fable")
[ "$code" = "200" ] || { echo "CODEXSETUP INSTALL SH HTTP $code"; codexset=0; }
grep -qF "BAKED_BASE_URL='http://127.0.0.1:18083/v1'" "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH BASE NOT BAKED"; codexset=0; }
grep -qF "BAKED_CONTEXT_WINDOW='131072'" "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH CTX NOT BAKED"; codexset=0; }
grep -qF "BAKED_COMPACT_PERCENT='90'" "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH COMPACT NOT BAKED"; codexset=0; }
grep -qF "BAKED_ACTION=''" "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH INSTALL ACTION NOT EMPTY"; codexset=0; }
grep -qF 'fable' "$OUT/codexsetup-install.sh" && { echo "CODEXSETUP SH OLD MODEL PARAMETER WAS BAKED"; codexset=0; }
grep -qF '严禁把模型名字显式写到编程工具的配置里' "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH HARD-RULE SENTENCE MISSING"; codexset=0; }
grep -qF 'web_search = "live"' "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH WEB SEARCH MODE MISSING"; codexset=0; }
grep -qF 'supports_standalone_web_search = true' "$OUT/codexsetup-install.sh" || { echo "CODEXSETUP SH PROVIDER CAPABILITY MISSING"; codexset=0; }
grep -qF 'model_catalog_json = ' "$OUT/codexsetup-install.sh" && { echo "CODEXSETUP SH STILL WRITES A CATALOG POINTER"; codexset=0; }
grep -qF 'debug models --bundled' "$OUT/codexsetup-install.sh" && { echo "CODEXSETUP SH STILL DUMPS A MODEL CATALOG"; codexset=0; }
grep -q $'\r' "$OUT/codexsetup-install.sh" && { echo "CODEXSETUP SH CARRIES CR"; codexset=0; }
code=$(curl -s -o "$OUT/codexsetup-install.ps1" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.ps1?base=http://127.0.0.1:18083/v1&ctx=131072&compact=90")
[ "$code" = "200" ] || { echo "CODEXSETUP INSTALL PS1 HTTP $code"; codexset=0; }
grep -qF "\$BAKED_BASE_URL = 'http://127.0.0.1:18083/v1'" "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 BASE NOT BAKED"; codexset=0; }
grep -qF "\$BAKED_CONTEXT_WINDOW = '131072'" "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 CTX NOT BAKED"; codexset=0; }
grep -qF "\$BAKED_COMPACT_PERCENT = '90'" "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 COMPACT NOT BAKED"; codexset=0; }
grep -qF "\$BAKED_ACTION = ''" "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 INSTALL ACTION NOT EMPTY"; codexset=0; }
grep -qF '严禁把模型名字显式写到编程工具的配置里' "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 HARD-RULE SENTENCE MISSING"; codexset=0; }
grep -qF 'web_search = "live"' "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 WEB SEARCH MODE MISSING"; codexset=0; }
grep -qF 'supports_standalone_web_search = true' "$OUT/codexsetup-install.ps1" || { echo "CODEXSETUP PS1 PROVIDER CAPABILITY MISSING"; codexset=0; }
grep -qF 'model_catalog_json = ' "$OUT/codexsetup-install.ps1" && { echo "CODEXSETUP PS1 STILL WRITES A CATALOG POINTER"; codexset=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?ctx=abc")
[ "$code" = "400" ] || { echo "CODEXSETUP BAD-CTX NOT 400 (got $code)"; codexset=0; }
code=$(curl -s -o /dev/null -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?action=keep")
[ "$code" = "400" ] || { echo "CODEXSETUP BAD-ACTION NOT 400 (got $code)"; codexset=0; }
code=$(curl -s -o "$OUT/codexsetup-restore.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?action=restore")
[ "$code" = "200" ] || { echo "CODEXSETUP RESTORE SH HTTP $code"; codexset=0; }
grep -qF "BAKED_ACTION='restore'" "$OUT/codexsetup-restore.sh" || { echo "CODEXSETUP RESTORE SH ACTION NOT BAKED"; codexset=0; }
code=$(curl -s -o "$OUT/codexsetup-restore.ps1" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.ps1?action=restore")
[ "$code" = "200" ] || { echo "CODEXSETUP RESTORE PS1 HTTP $code"; codexset=0; }
grep -qF "\$BAKED_ACTION = 'restore'" "$OUT/codexsetup-restore.ps1" || { echo "CODEXSETUP RESTORE PS1 ACTION NOT BAKED"; codexset=0; }

# Functional sh install: isolated CODEX_HOME shaped like a real machine (a user permission key, a model pin,
# an unrelated reasoning key and a profiles section, plus a user-owned models.json). The install rebuilds
# config.toml as a fresh Codex install plus the Proxy429 wiring, the shared window settings and
# configuration-only web access: permission settings survive, every other key/section is dropped, there is NO
# model pin, NO model catalog and NO model name - Codex keeps its own built-in model names.
GX="$OUT/codexhome"
rm -rf "$GX"; mkdir -p "$GX"
cat > "$GX/config.toml" <<'EOF'
# user settings kept across setups
approval_policy = "never"
model = "o3"
model_reasoning_effort = "low"

[profiles.work]
  model = "o3"
EOF
cp "$GX/config.toml" "$OUT/codex-orig.toml"
printf '{"models":[{"slug":"user-owned"}]}\n' > "$GX/models.json"
cp "$GX/models.json" "$OUT/codex-user-models.json"
CODEX_HOME="$GX" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-install.sh" >"$OUT/codex-install.log" 2>&1 || { echo "CODEX SCRIPT INSTALL FAILED"; tail -5 "$OUT/codex-install.log"; codexset=0; }
cfg="$GX/config.toml"
grep -qF '[model_providers.proxy429]' "$cfg" || { echo "CODEX SCRIPT: provider block missing"; codexset=0; }
grep -qF 'model_provider = "proxy429"' "$cfg" || { echo "CODEX SCRIPT: model_provider not written"; codexset=0; }
grep -qF 'forced_login_method = "api"' "$cfg" || { echo "CODEX SCRIPT: forced_login_method not written"; codexset=0; }
grep -qF 'base_url = "http://127.0.0.1:18083/v1"' "$cfg" || { echo "CODEX SCRIPT: provider base_url wrong"; codexset=0; }
grep -qF 'experimental_bearer_token = "proxy429"' "$cfg" || { echo "CODEX SCRIPT: bearer placeholder missing"; codexset=0; }
grep -qF 'model_context_window = 131072' "$cfg" || { echo "CODEX SCRIPT: model_context_window not written"; codexset=0; }
grep -qF 'model_auto_compact_token_limit = 117964' "$cfg" || { echo "CODEX SCRIPT: model_auto_compact_token_limit not written (floor(131072*90/100))"; codexset=0; }
grep -qF 'web_search = "live"' "$cfg" || { echo "CODEX SCRIPT: web_search mode not written"; codexset=0; }
grep -qF 'supports_standalone_web_search = true' "$cfg" || { echo "CODEX SCRIPT: provider search capability not written"; codexset=0; }
grep -qF 'standalone_web_search = true' "$cfg" || { echo "CODEX SCRIPT: features.standalone_web_search not written"; codexset=0; }
grep -qF 'approval_policy = "never"' "$cfg" || { echo "CODEX SCRIPT: user permission key lost"; codexset=0; }
grep -q '^model = ' "$cfg" && { echo "CODEX SCRIPT: install left a model pin"; codexset=0; }
grep -qF 'model_reasoning_effort' "$cfg" && { echo "CODEX SCRIPT: install kept a non-permission top-level key"; codexset=0; }
grep -qF '[profiles' "$cfg" && { echo "CODEX SCRIPT: install kept a profiles section"; codexset=0; }
grep -qF 'model_catalog_json' "$cfg" && { echo "CODEX SCRIPT: install wrote a model catalog pointer"; codexset=0; }
grep -qF 'proxy429-models.json' "$cfg" && { echo "CODEX SCRIPT: config references a model catalog file"; codexset=0; }
[ -f "$GX/proxy429-models.json" ] && { echo "CODEX SCRIPT: install wrote a model catalog file"; codexset=0; }
grep -qF 'Wrote proxy429-models.json' "$OUT/codex-install.log" && { echo "CODEX SCRIPT: install log reports a catalog write"; codexset=0; }
cmp -s "$OUT/codex-user-models.json" "$GX/models.json" || { echo "CODEX SCRIPT: install touched the user models.json"; codexset=0; }
[ -f "$GX/backup-proxy429/models.json" ] && { echo "CODEX SCRIPT: install quarantined the user models.json"; codexset=0; }
grep -q $'\r' "$cfg" && { echo "CODEX SCRIPT: output carries CR"; codexset=0; }
# The rebuilt file is exactly the fresh-install shape: the single kept permission key, the wiring, the two
# window keys, the web-search mode and the provider capability - nothing else (byte-level lock).
cat > "$OUT/codex-state.toml" <<EOF
approval_policy = "never"
model_provider = "proxy429"
forced_login_method = "api"
model_context_window = 131072
model_auto_compact_token_limit = 117964
web_search = "live"

[model_providers.proxy429]
name = "Proxy429 Local Proxy"
base_url = "http://127.0.0.1:18083/v1"
wire_api = "responses"
supports_standalone_web_search = true
experimental_bearer_token = "proxy429"

[features]
standalone_web_search = true
EOF
cmp -s "$OUT/codex-state.toml" "$cfg" || { echo "CODEX SCRIPT: install is not the expected fresh-install shape"; codexset=0; }
grep -qF "Rebuilt config.toml from scratch (fresh Codex install + this script's provider wiring)" "$OUT/codex-install.log" || { echo "CODEX SCRIPT: install did not report the rebuild"; codexset=0; }
grep -qF 'Dropped top-level keys: model, model_reasoning_effort' "$OUT/codex-install.log" || { echo "CODEX SCRIPT: install did not report the dropped keys"; codexset=0; }
grep -qF 'Dropped sections: profiles.work' "$OUT/codex-install.log" || { echo "CODEX SCRIPT: install did not report the dropped section"; codexset=0; }
grep -qF 'Context window: 131072 tokens; auto-compact at 90% (model_auto_compact_token_limit = 117964)' "$OUT/codex-install.log" || { echo "CODEX SCRIPT: install did not report the window values"; codexset=0; }
grep -qF '(permissions kept, Proxy429 wiring written)' "$OUT/codex-install.log" || { echo "CODEX SCRIPT: install completion line missing"; codexset=0; }
grep -qF 'codex app-server daemon restart' "$OUT/codex-install.log" || { echo "CODEX SCRIPT: daemon-restart hint missing"; codexset=0; }
grep -qx 'script_version=2.2.0' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest script_version missing"; codexset=0; }
grep -qx 'model_slug=__keep__' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest keep slug missing"; codexset=0; }
grep -qx 'catalog_value=' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest catalog_value should be empty"; codexset=0; }
grep -qx 'original_config_existed=1' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest original_config_existed wrong"; codexset=0; }
grep -qx 'base_url=http://127.0.0.1:18083/v1' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest base_url missing"; codexset=0; }
grep -qx -- '--- config.toml changes ---' "$GX/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest change report missing"; codexset=0; }
cmp -s "$OUT/codex-orig.toml" "$GX/backup-proxy429/config.toml" || { echo "CODEX SCRIPT: pre-install backup is not byte-exact"; codexset=0; }
[ -f "$GX/backup-proxy429/config.toml.prev" ] && { echo "CODEX SCRIPT: install wrote a config.toml.prev (only a rerun snapshots)"; codexset=0; }
# Rerun with a new window: the wiring and window keys are refreshed, the pre-rewrite file snapshotted, and the
# result is again byte-exactly the fresh-install shape. The user models.json is still untouched.
code=$(curl -s -o "$OUT/codexsetup-rerun.sh" -w "%{http_code}" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?base=http://127.0.0.1:18083/v1&ctx=200000&compact=85")
[ "$code" = "200" ] || { echo "CODEXSETUP RERUN HTTP $code"; codexset=0; }
cp "$cfg" "$OUT/codex-first.toml"
CODEX_HOME="$GX" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-rerun.sh" >"$OUT/codex-install2.log" 2>&1 || { echo "CODEX SCRIPT RERUN FAILED"; tail -5 "$OUT/codex-install2.log"; codexset=0; }
grep -qF 'model_context_window = 200000' "$cfg" || { echo "CODEX SCRIPT: rerun did not refresh model_context_window"; codexset=0; }
grep -qF 'model_auto_compact_token_limit = 170000' "$cfg" || { echo "CODEX SCRIPT: rerun did not refresh model_auto_compact_token_limit (floor(200000*85/100))"; codexset=0; }
grep -qF 'model_context_window = 131072' "$cfg" && { echo "CODEX SCRIPT: rerun left the old window value"; codexset=0; }
cmp -s "$OUT/codex-first.toml" "$GX/backup-proxy429/config.toml.prev" || { echo "CODEX SCRIPT: rerun did not snapshot the pre-rewrite config"; codexset=0; }
grep -qF '(permissions kept, Proxy429 wiring refreshed)' "$OUT/codex-install2.log" || { echo "CODEX SCRIPT: rerun completion line missing"; codexset=0; }
grep -qF 'Wrote proxy429-models.json' "$OUT/codex-install2.log" && { echo "CODEX SCRIPT: rerun wrote a catalog"; codexset=0; }
cmp -s "$OUT/codex-user-models.json" "$GX/models.json" || { echo "CODEX SCRIPT: rerun touched the user models.json"; codexset=0; }
cat > "$OUT/codex-state2.toml" <<EOF
approval_policy = "never"
model_provider = "proxy429"
forced_login_method = "api"
model_context_window = 200000
model_auto_compact_token_limit = 170000
web_search = "live"

[model_providers.proxy429]
name = "Proxy429 Local Proxy"
base_url = "http://127.0.0.1:18083/v1"
wire_api = "responses"
supports_standalone_web_search = true
experimental_bearer_token = "proxy429"

[features]
standalone_web_search = true
EOF
cmp -s "$OUT/codex-state2.toml" "$cfg" || { echo "CODEX SCRIPT: rerun is not the expected fresh-install shape"; codexset=0; }
# Restore: piped stdin answers the confirmation; config bytes return to the pre-install fixture, the backup
# directory is removed and the user models.json stays exactly where it was (this version owns no catalog).
printf 'y\n' | CODEX_HOME="$GX" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-restore.sh" >"$OUT/codex-restore.log" 2>&1 || { echo "CODEX SCRIPT RESTORE FAILED"; tail -5 "$OUT/codex-restore.log"; codexset=0; }
cmp -s "$OUT/codex-orig.toml" "$cfg" || { echo "CODEX SCRIPT: restore did not bring back the original config bytes"; codexset=0; }
[ -d "$GX/backup-proxy429" ] && { echo "CODEX SCRIPT: restore left the backup directory"; codexset=0; }
[ -f "$GX/backup-proxy429/models.json" ] && { echo "CODEX SCRIPT: restore left a models.json backup"; codexset=0; }
cmp -s "$OUT/codex-user-models.json" "$GX/models.json" || { echo "CODEX SCRIPT: restore touched the user models.json"; codexset=0; }
grep -qF 'proxy429-models.json deleted' "$OUT/codex-restore.log" && { echo "CODEX SCRIPT: restore deleted a catalog this install never wrote"; codexset=0; }
grep -qF 'this version wrote no catalog' "$OUT/codex-restore.log" || { echo "CODEX SCRIPT: restore did not explain the untouched catalog path"; codexset=0; }

# A user-owned proxy429-models.json is never claimed: install/rerun/restore leave it byte-exact, the written
# config points at no catalog, and the manifest records an empty catalog_value.
GF="$OUT/codexhome-foreigncat"
rm -rf "$GF"; mkdir -p "$GF"
printf 'approval_policy = "never"\n' > "$GF/config.toml"
printf '{"models":[{"slug":"my-own-model"}]}\n' > "$GF/proxy429-models.json"
cp "$GF/proxy429-models.json" "$OUT/foreigncat-orig.json"
CODEX_HOME="$GF" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-install.sh" >"$OUT/codex-foreigncat-install.log" 2>&1 || { echo "CODEX SCRIPT FOREIGN-CAT INSTALL FAILED"; tail -5 "$OUT/codex-foreigncat-install.log"; codexset=0; }
grep -qF 'model_provider = "proxy429"' "$GF/config.toml" || { echo "CODEX SCRIPT: foreign-cat install did not write the provider"; codexset=0; }
cmp -s "$OUT/foreigncat-orig.json" "$GF/proxy429-models.json" || { echo "CODEX SCRIPT: install touched the user catalog"; codexset=0; }
[ -f "$GF/backup-proxy429/proxy429-models.json.user" ] && { echo "CODEX SCRIPT: install parked the user catalog"; codexset=0; }
grep -qF 'model_catalog_json' "$GF/config.toml" && { echo "CODEX SCRIPT: foreign-cat install referenced the user catalog"; codexset=0; }
grep -qx 'catalog_value=' "$GF/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: foreign-cat manifest should not claim a catalog"; codexset=0; }
CODEX_HOME="$GF" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-install.sh" >"$OUT/codex-foreigncat-rerun.log" 2>&1 || { echo "CODEX SCRIPT FOREIGN-CAT RERUN FAILED"; tail -5 "$OUT/codex-foreigncat-rerun.log"; codexset=0; }
cmp -s "$OUT/foreigncat-orig.json" "$GF/proxy429-models.json" || { echo "CODEX SCRIPT: rerun touched the user catalog"; codexset=0; }
printf 'y\n' | CODEX_HOME="$GF" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-restore.sh" >"$OUT/codex-foreigncat-restore.log" 2>&1 || { echo "CODEX SCRIPT FOREIGN-CAT RESTORE FAILED"; tail -5 "$OUT/codex-foreigncat-restore.log"; codexset=0; }
cmp -s "$OUT/foreigncat-orig.json" "$GF/proxy429-models.json" || { echo "CODEX SCRIPT: restore touched the user catalog"; codexset=0; }

# A pinned install from an older version: its manifest records a non-empty catalog_value because that
# version wrote the catalog itself. A rerun under the current contract deletes exactly that script-owned
# file, rebuilds the config without any model pin or catalog pointer (Codex keeps its own built-in model
# names), writes the configuration-only web access and normalizes the manifest to an empty catalog_value.
GL="$OUT/codexhome-legacycat"
rm -rf "$GL"; mkdir -p "$GL/backup-proxy429"
cat > "$GL/config.toml" <<EOF
approval_policy = "never"
model_provider = "proxy429"
model = "fable"
model_catalog_json = "$GL/proxy429-models.json"

[model_providers.proxy429]
name = "Proxy429 Local Proxy"
base_url = "http://127.0.0.1:18083/v1"
wire_api = "responses"
experimental_bearer_token = "proxy429"
EOF
cat > "$GL/backup-proxy429/config.toml" <<'EOF'
approval_policy = "never"
model = "o3"
EOF
cat > "$GL/backup-proxy429/manifest.txt" <<EOF
script_version=1.3.2
original_config_existed=1
original_models_json_existed=1
catalog_value=$GL/proxy429-models.json
model_slug=fable
EOF
printf '{"models":[{"slug":"old-script-model"}]}\n' > "$GL/proxy429-models.json"
CODEX_HOME="$GL" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-install.sh" >"$OUT/codex-legacycat.log" 2>&1 || { echo "CODEX SCRIPT LEGACY-CAT RERUN FAILED"; tail -5 "$OUT/codex-legacycat.log"; codexset=0; }
grep -q '^model = ' "$GL/config.toml" && { echo "CODEX SCRIPT: legacy-cat rerun left a model line"; codexset=0; }
grep -qx 'model = "o3"' "$GL/config.toml" && { echo "CODEX SCRIPT: legacy-cat rerun resurrected the backup model line"; codexset=0; }
grep -qF 'model_catalog_json' "$GL/config.toml" && { echo "CODEX SCRIPT: legacy-cat rerun wrote a catalog pointer"; codexset=0; }
[ -f "$GL/proxy429-models.json" ] && { echo "CODEX SCRIPT: legacy-cat rerun left the script-owned catalog"; codexset=0; }
grep -qF 'Deleted the leftover model catalog of an older script version (proxy429-models.json)' "$OUT/codex-legacycat.log" || { echo "CODEX SCRIPT: legacy-cat rerun did not report the catalog deletion"; codexset=0; }
grep -qF 'Wrote proxy429-models.json' "$OUT/codex-legacycat.log" && { echo "CODEX SCRIPT: legacy-cat rerun wrote a catalog"; codexset=0; }
grep -qx 'model_slug=__keep__' "$GL/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: legacy-cat manifest keep slug missing"; codexset=0; }
grep -qx 'catalog_value=' "$GL/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: legacy-cat manifest catalog_value not normalized"; codexset=0; }
grep -qF 'approval_policy = "never"' "$GL/config.toml" || { echo "CODEX SCRIPT: legacy-cat rerun lost the permission key"; codexset=0; }
grep -qF 'model_context_window = 131072' "$GL/config.toml" || { echo "CODEX SCRIPT: legacy-cat rerun lost the window keys"; codexset=0; }
grep -qF 'web_search = "live"' "$GL/config.toml" || { echo "CODEX SCRIPT: legacy-cat rerun lost the web-search mode"; codexset=0; }
grep -qF 'supports_standalone_web_search = true' "$GL/config.toml" || { echo "CODEX SCRIPT: legacy-cat rerun lost the provider search capability"; codexset=0; }

# Menu option 1 on an unbaked script (interactive variant): the menu appears when a backup exists, answer 1,
# then the rerun recovers the base URL from the existing provider block (BOM-hidden first key, inline comment
# stripped) instead of the stale manifest base_url. The window values come from the console query.
GM="$OUT/codexhome-menu"
rm -rf "$GM"; mkdir -p "$GM/backup-proxy429"
printf '\357\273\277approval_policy = "never"\n\n[model_providers.proxy429]\nname = "Proxy429 Local Proxy"\nbase_url = "http://127.0.0.1:18083/v1" # laptop\nwire_api = "responses"\n' > "$GM/config.toml"
cat > "$GM/backup-proxy429/config.toml" <<'EOF'
approval_policy = "never"
EOF
cat > "$GM/backup-proxy429/manifest.txt" <<'EOF'
script_version=1.4.0
original_config_existed=1
base_url=http://127.0.0.1:19999/v1
catalog_value=
model_slug=__keep__
EOF
curl -s -o "$OUT/codexsetup-menu.sh" --max-time 10 "http://127.0.0.1:18083/__codexsetup.sh?ctx=131072&compact=90"
grep -qF 'Enter 1 / 2 [1]:' "$OUT/codexsetup-menu.sh" || { echo "CODEX SCRIPT: two-action menu prompt missing from the served script"; codexset=0; }
printf '1\n' | CODEX_HOME="$GM" PROXY429_SKIP_PROXY_FIX=1 "$SHBIN" "$OUT/codexsetup-menu.sh" >"$OUT/codex-menu.log" 2>&1 || { echo "CODEX SCRIPT MENU-1 FAILED"; tail -5 "$OUT/codex-menu.log"; codexset=0; }
grep -qF 'Choose an action:' "$OUT/codex-menu.log" || { echo "CODEX SCRIPT: menu not shown"; codexset=0; }
grep -qF '1. Write the proxy config' "$OUT/codex-menu.log" || { echo "CODEX SCRIPT: menu install option missing"; codexset=0; }
grep -qF '2. Restore the pre-install state' "$OUT/codex-menu.log" || { echo "CODEX SCRIPT: menu restore option missing"; codexset=0; }
grep -qF '(permissions kept, Proxy429 wiring refreshed)' "$OUT/codex-menu.log" || { echo "CODEX SCRIPT: menu 1 did not take the rerun path"; codexset=0; }
grep -qF 'approval_policy = "never"' "$GM/config.toml" || { echo "CODEX SCRIPT: menu 1 dropped the first key behind a UTF-8 BOM"; codexset=0; }
grep -qF 'base_url = "http://127.0.0.1:18083/v1"' "$GM/config.toml" || { echo "CODEX SCRIPT: recovered base_url missing or not clean"; codexset=0; }
grep -qx 'base_url=http://127.0.0.1:18083/v1' "$GM/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: manifest base_url not synced from the provider block"; codexset=0; }
grep -qF 'laptop' "$GM/config.toml" && { echo "CODEX SCRIPT: inline comment leaked into the rebuilt config"; codexset=0; }
grep -qF 'model_context_window = 131072' "$GM/config.toml" || { echo "CODEX SCRIPT: menu 1 lost the console window"; codexset=0; }
grep -qF 'model_auto_compact_token_limit = 117964' "$GM/config.toml" || { echo "CODEX SCRIPT: menu 1 lost the compact limit (floor(131072*90/100))"; codexset=0; }
grep -q '^model = ' "$GM/config.toml" && { echo "CODEX SCRIPT: menu 1 pinned a model"; codexset=0; }
[ -f "$GM/proxy429-models.json" ] && { echo "CODEX SCRIPT: menu 1 wrote a model catalog"; codexset=0; }
grep -qF 'model_catalog_json' "$GM/config.toml" && { echo "CODEX SCRIPT: menu 1 wrote a catalog pointer"; codexset=0; }
grep -qF 'web_search = "live"' "$GM/config.toml" || { echo "CODEX SCRIPT: menu 1 lost the web-search mode"; codexset=0; }
grep -qF 'supports_standalone_web_search = true' "$GM/config.toml" || { echo "CODEX SCRIPT: menu 1 lost the provider search capability"; codexset=0; }
grep -qx 'catalog_value=' "$GM/backup-proxy429/manifest.txt" || { echo "CODEX SCRIPT: menu 1 manifest catalog_value should stay empty"; codexset=0; }
printf '\357\273\277' > "$OUT/bom-prefix.bin"
head -c 3 "$GM/config.toml" > "$OUT/bom-head.bin"
cmp -s "$OUT/bom-prefix.bin" "$OUT/bom-head.bin" && { echo "CODEX SCRIPT: rebuilt config still carries a BOM"; codexset=0; }
[ "$codexset" = 1 ] && echo "CODEX SETUP SMOKE PASS" || { echo "CODEX SETUP SMOKE FAIL"; exit 1; }

echo "page classifier(codex) log lines: $(grep -c 'classifier(codex)' "$OUT/data.json")"
[ "$clsok" = 1 ] && echo "CLS SMOKE PASS" || { echo "CLS SMOKE FAIL"; exit 1; }
if [ "$pairs" = "$want" ]; then echo "SMOKE PASS"; else echo "SMOKE FAIL (want [$want])"; exit 1; fi
