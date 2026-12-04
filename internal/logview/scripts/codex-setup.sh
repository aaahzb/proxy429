#!/usr/bin/env bash
# Codex <-> Proxy429 one-click setup (macOS / Linux)
#
# Usage:
#   bash ./codex-setup.sh
#   (usually without saving to disk: the web console Config tab gives you
#     bash <(curl -fsSL <proxy-address>/__codexsetup.sh?...)
#   with the address/model baked in for the current config - zero interaction)
#
# Menu (interactive variant without baked parameters):
#   1 = use gpt-5-codex (matches the gpt-5* route in the proxy config template)
#   2 = use claude-fable-5 (adaptive thinking on by default)
#   3 = custom model name
#   4 = leave Codex's own model choice alone (no model pin; on a re-run over a
#       config that still carries an earlier pin this undoes that pin and
#       catalog, so Codex uses its built-in default,
#       e.g. gpt-6.2-sol, or the model line this config had before the
#       install; match it with a gpt-* route pattern)
#   9 = restore the default config (remove everything this script wrote)
#
# Same logic as codex-setup.ps1 (Windows). Structure follows DeepSeek's official
# codex-deepseek-setup script: backup/restore + surgical config.toml rewrite +
# model catalog (model_catalog_json) + atomic writes, plus a loopback NO_PROXY
# auto-fix when a system proxy would hijack 127.0.0.1 (macOS: launchd
# environment + login item; Linux: detect and advise only). This proxy does not
# verify the token (the real upstream key is injected by the matching route's
# api field), so there is no API-key prompt, only a placeholder.

set -uo pipefail

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='1.3.3'
PROVIDER_ID='proxy429'
DEFAULT_BASE_URL='http://127.0.0.1:8081/v1'
BACKUP_DIRNAME='backup-proxy429'
CATALOG_FILENAME='proxy429-models.json'
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it

# The command shown on the web console Config tab fetches a baked variant from
# this proxy: these empty strings get replaced with real values
# (replacement anchors, do not change the format). Non-empty values skip the
# corresponding prompts, so paste-and-run works.
# BAKED_MODEL = __restore__ goes straight to restore; __keep__ leaves Codex's
# own model choice alone (no model pin AND no catalog: with a catalog
# configured but no top-level model, Codex adopts the catalog's first entry as
# the default model, the opposite of leaving the choice alone - probe-verified
# on 0.173.0). Over an earlier install whose config still carries that
# install's pin, __keep__ undoes it: the model/model_catalog_json lines go back
# to their pre-install state.
# BAKED_CATALOG is a comma-separated model list (one representative name per
# routes pattern), all listed in the Codex /model menu.
# BAKED_CONTEXT_WINDOW / BAKED_COMPACT_PERCENT override the catalog's context
# window and auto-compact percent (digits only, validated server-side).
BAKED_BASE_URL=''
BAKED_MODEL=''
BAKED_CATALOG=''
BAKED_CONTEXT_WINDOW=''
BAKED_COMPACT_PERCENT=''

MODEL_SLUG=''   # chosen from the menu or baked in
BASE_URL=''     # asked at install time or baked in
IS_KEEP=0       # 1 = __keep__: no model pin; a switch undoes an earlier pin still in the config

# catalog context declarations: defaults match the cc-switch template (256k, compact at 95%)
CONTEXT_WINDOW=262144
COMPACT_PERCENT=95
[ -n "$BAKED_CONTEXT_WINDOW" ]  && CONTEXT_WINDOW="$BAKED_CONTEXT_WINDOW"
[ -n "$BAKED_COMPACT_PERCENT" ] && COMPACT_PERCENT="$BAKED_COMPACT_PERCENT"

# ---------------------------------------------------------------- output helpers

if [ -t 1 ]; then
  C_RST=$'\033[0m'; C_B=$'\033[1m'; C_RED=$'\033[31m'
  C_GRN=$'\033[32m'; C_YEL=$'\033[33m'; C_DIM=$'\033[2m'
else
  C_RST=''; C_B=''; C_RED=''; C_GRN=''; C_YEL=''; C_DIM=''
fi

info() { printf '%s\n' "$*"; }
ok()   { printf '%s[OK]%s %s\n' "$C_GRN" "$C_RST" "$*"; }
warn() { printf '%s[!]%s  %s\n' "$C_YEL" "$C_RST" "$*"; }
dim()  { printf '%s%s%s\n' "$C_DIM" "$*" "$C_RST"; }
die()  { printf '\n%s[X] %s%s\n' "$C_RED" "$*" "$C_RST" >&2; exit 1; }
head1(){ printf '\n%s%s%s\n' "$C_B" "$*" "$C_RST"; }

# Read user input: when stdin is a pipe (printf ... | script, automated tests)
# read stdin first; when it is a terminal or exhausted, read /dev/tty.
# Compatible with both curl ... | bash and bash <(curl ...).
read_tty() {
  local __var="$1" __prompt="$2" __ans='' __got=1
  if [ ! -t 0 ]; then
    printf '%s' "$__prompt"
    if IFS= read -r __ans; then __got=0; fi
  fi
  if [ "$__got" -ne 0 ] && [ -r /dev/tty ]; then
    printf '%s' "$__prompt" > /dev/tty
    IFS= read -r __ans < /dev/tty || __ans=''
  fi
  eval "$__var=\$__ans"
}

# ---------------------------------------------------------------- paths

CODEX_HOME_DIR="${CODEX_HOME:-$HOME/.codex}"
CONFIG_PATH="$CODEX_HOME_DIR/config.toml"
MODELS_PATH="$CODEX_HOME_DIR/$CATALOG_FILENAME"
BACKUP_DIR="$CODEX_HOME_DIR/$BACKUP_DIRNAME"
BACKUP_CONFIG="$BACKUP_DIR/config.toml"
MANIFEST="$BACKUP_DIR/manifest.txt"

# With the default path, ~ is verified to work (Codex expands it); with a custom
# CODEX_HOME, writing the absolute path is safer
if [ -n "${CODEX_HOME:-}" ]; then
  CATALOG_VALUE="$MODELS_PATH"
else
  CATALOG_VALUE="~/.codex/$CATALOG_FILENAME"
fi
# Same as the ps1: catalog paths always use forward slashes (backslashes are
# escape characters in TOML; under git-bash CODEX_HOME may be a Windows path
# with backslashes)
CATALOG_VALUE="${CATALOG_VALUE//\\//}"

# ---------------------------------------------------------------- model catalog (models.json)

find_python() {
  local cand
  for cand in python3 python; do
    if command -v "$cand" >/dev/null 2>&1; then printf '%s' "$cand"; return 0; fi
  done
  printf ''
}

# Entry fields match New-CatalogEntry in codex-setup.ps1 (cc-switch's native
# responses catalog template minimal set + apply_patch_tool_type=freeform +
# minimal_client_version; freeform apply_patch needs Codex 0.144.0+, and this
# proxy supports freeform custom tools).
# $1=slug $2=priority; the slug is already validated (no quotes/backslashes),
# so direct interpolation is safe.
print_catalog_entry() {
  cat <<ENTRY
    {
      "slug": "$1",
      "display_name": "$1",
      "description": "Served via Proxy429 local proxy.",
      "base_instructions": "You are Codex, a coding agent. You and the user share the same workspace and collaborate to achieve the user's goals.",
      "default_reasoning_level": "high",
      "supported_reasoning_levels": [
        { "effort": "none",   "description": "Disable thinking" },
        { "effort": "low",    "description": "Light reasoning" },
        { "effort": "medium", "description": "Medium reasoning" },
        { "effort": "high",   "description": "Deep reasoning for complex problems" },
        { "effort": "max",    "description": "Maximum reasoning depth" }
      ],
      "shell_type": "shell_command",
      "apply_patch_tool_type": "freeform",
      "minimal_client_version": "0.144.0",
      "visibility": "list",
      "supported_in_api": true,
      "priority": $2,
      "supports_reasoning_summaries": true,
      "default_reasoning_summary": "none",
      "support_verbosity": false,
      "truncation_policy": { "mode": "tokens", "limit": 10000 },
      "supports_parallel_tool_calls": false,
      "supports_image_detail_original": false,
      "context_window": $CONTEXT_WINDOW,
      "max_context_window": $CONTEXT_WINDOW,
      "effective_context_window_percent": $COMPACT_PERCENT,
      "experimental_supported_tools": [],
      "input_modalities": [ "text", "image" ],
      "supports_search_tool": true
    }
ENTRY
}

SLUGS=()
NSLUGS=0
add_slug() {
  # ${arr[@]+...}: expanding an empty array under set -u is safe on bash 3.2;
  # exact one-by-one comparison, unaffected by the caller's IFS
  local x
  for x in ${SLUGS[@]+"${SLUGS[@]}"}; do
    [ "$x" = "$1" ] && return 0
  done
  SLUGS[$NSLUGS]="$1"; NSLUGS=$((NSLUGS+1))
}

# Extract the slug list from an existing models.json (keeps manually added
# entries): prefer python parsing, fall back to sed
extract_slugs() {
  local out='' py
  py=$(find_python)
  if [ -n "$py" ]; then
    out=$("$py" - "$1" <<'PYX' 2>/dev/null
import json,sys
try:
    with open(sys.argv[1],encoding='utf-8') as f:
        d=json.load(f)
    print(' '.join(m['slug'] for m in d.get('models',[]) if isinstance(m,dict) and m.get('slug')))
except Exception:
    pass
PYX
)
  fi
  if [ -z "$out" ]; then
    out=$(sed -n 's/.*"slug"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$1" 2>/dev/null | tr '\n' ' ')
  fi
  printf '%s' "$out"
}

# Catalog content = the baked list (BAKED_CATALOG, one representative name per
# routes pattern) or the two built-in demo models
#           + the currently selected model + other slugs from an existing
#             catalog (custom entries survive a model switch)
collect_slugs() {
  SLUGS=(); NSLUGS=0
  local s
  if [ -n "$BAKED_CATALOG" ]; then
    # read the comma-separated list line by line (no local IFS=',' here: bash
    # dynamic scoping would leak it into word-splitting inside add_slug/extract)
    while IFS= read -r s; do
      s=$(_trim "$s")
      [ -n "$s" ] && add_slug "$s"
    done <<SLUG_LIST
$(printf '%s' "$BAKED_CATALOG" | tr ',' '\n')
SLUG_LIST
  else
    add_slug 'gpt-5-codex'
    add_slug 'claude-fable-5'
  fi
  [ -n "$MODEL_SLUG" ] && [ "$MODEL_SLUG" != '__keep__' ] && add_slug "$MODEL_SLUG"
  if [ -f "$MODELS_PATH" ]; then
    for s in $(extract_slugs "$MODELS_PATH"); do
      [ -n "$s" ] && add_slug "$s"
    done
  fi
}

write_models_json() {
  collect_slugs
  local entries=() ne=0 i=0
  while [ "$i" -lt "$NSLUGS" ]; do
    entries[$ne]=$(print_catalog_entry "${SLUGS[$i]}" $((i+1)))
    ne=$((ne+1)); i=$((i+1))
  done
  {
    printf '{\n  "models": [\n'
    i=0
    while [ "$i" -lt "$ne" ]; do
      printf '%s' "${entries[$i]}"
      if [ "$i" -lt $((ne-1)) ]; then printf ',\n'; else printf '\n'; fi
      i=$((i+1))
    done
    printf '  ]\n}\n'
  } > "$1"
}

# Validate the freshly written models.json: valid JSON containing the selected
# model; falls back to grep without python.
# MODELS_JSON_PARSED=1 means a full parse happened (for the report).
MODELS_JSON_PARSED=0
check_models_json() {
  local py="$1" f="$2"
  MODELS_JSON_PARSED=0
  if [ -n "$py" ]; then
    if "$py" - "$f" "$MODEL_SLUG" <<'PYJSON' 2>/dev/null
import json,sys
with open(sys.argv[1],encoding='utf-8') as f:
    d=json.load(f)
ms=d['models']
assert isinstance(ms,list) and len(ms)>=1, 'models must not be empty'
slugs={m.get('slug') for m in ms}
assert sys.argv[2] in slugs, sys.argv[2]+' missing'
PYJSON
    then
      MODELS_JSON_PARSED=1
      return 0
    fi
    return 1
  fi
  grep -q "\"$MODEL_SLUG\"" "$f"
}

# ---------------------------------------------------------------- restore (menu 9)

do_restore() {
  head1 'Restore default Codex config (remove proxy429 settings)'
  [ -d "$BACKUP_DIR" ] || die "Backup directory not found:
  $BACKUP_DIR
Nothing to restore - this script was probably never installed, or was already restored."

  local had_config=1
  if [ -f "$MANIFEST" ] && grep -q '^original_config_existed=0$' "$MANIFEST" 2>/dev/null; then
    had_config=0
  fi

  # Delete the catalog file only when this script wrote it: a keep install never
  # writes one, so a catalog that already existed before the install must
  # survive. Legacy manifests carry no catalog_value line and keep the
  # historical always-delete behavior.
  local drop_catalog=1
  if [ -f "$MANIFEST" ] && grep -q '^catalog_value=$' "$MANIFEST" 2>/dev/null; then
    drop_catalog=0
  fi

  local n=1
  info ''
  info 'The following will be performed:'
  if [ "$had_config" -eq 1 ]; then
    [ -f "$BACKUP_CONFIG" ] || die "Backup is corrupt: missing $BACKUP_CONFIG"
    info "  $n. Delete current $CONFIG_PATH"; n=$((n+1))
    info "     ${C_YEL}(changes made to this file after installation will be lost)${C_RST}"
    info "  $n. Restore config.toml from backup"; n=$((n+1))
  else
    info "  $n. Delete $CONFIG_PATH"; n=$((n+1))
    info "     ${C_DIM}(this file did not exist before installation)${C_RST}"
  fi
  if [ "$drop_catalog" -eq 1 ]; then
    info "  $n. Delete $MODELS_PATH"; n=$((n+1))
  else
    info "  $n. Leave $MODELS_PATH untouched"; n=$((n+1))
    info "     ${C_DIM}(no script-written catalog to remove: a keep install never writes one, and a keep rerun already deleted the one an earlier pin wrote)${C_RST}"
  fi
  info "  $n. Delete backup directory $BACKUP_DIR"

  local agent_plist="$HOME/Library/LaunchAgents/$LAUNCHAGENT_LABEL.plist"
  local rm_agent=0
  if [ -f "$agent_plist" ]; then
    rm_agent=1
    n=$((n+1))
    info "  $n. Remove login item $agent_plist"
    info "     ${C_DIM}(re-applies loopback NO_PROXY at every login; written by this script on macOS)${C_RST}"
  fi
  info ''

  local ans=''
  read_tty ans 'Proceed with restore? Type y to continue, anything else to cancel: '
  case "$ans" in
    y|Y|yes|YES) ;;
    *) info 'Cancelled; no files were modified.'; exit 0 ;;
  esac

  if [ "$drop_catalog" -eq 1 ]; then
    rm -f "$MODELS_PATH"
  fi
  if [ "$had_config" -eq 1 ]; then
    cp "$BACKUP_CONFIG" "$CONFIG_PATH" || die 'Failed to restore config.toml'
    ok 'config.toml restored'
  else
    rm -f "$CONFIG_PATH"
    ok 'config.toml deleted (it did not exist before installation)'
  fi
  if [ "$drop_catalog" -eq 1 ]; then
    ok "$CATALOG_FILENAME deleted"
  else
    ok "$CATALOG_FILENAME left untouched (the script has no catalog file of its own to remove)"
  fi

  rm -rf "$BACKUP_DIR"
  ok 'backup directory cleaned up'

  if [ "$rm_agent" -eq 1 ]; then
    launchctl bootout "gui/$(id -u 2>/dev/null)/$LAUNCHAGENT_LABEL" 2>/dev/null
    rm -f "$agent_plist"
    ok 'login item removed'
    dim '  (this login session keeps NO_PROXY until logout; clear now with: launchctl unsetenv NO_PROXY; launchctl unsetenv no_proxy)'
  fi
  info ''
  ok 'Restore complete; Codex config is back to its pre-install state.'
  info ''
  warn 'Restart Codex for this to take effect (config.toml is only read at startup)'
  exit 0
}

# ---------------------------------------------------------------- TOML scanner

# Character-by-character state machine: track bracket depth and multi-line
# strings to recognize real section headers
_depth=0
_mlstate=''

_scan_line() {
  # local arguments are expanded before assignment (bash 3.2); ${#line} cannot
  # share one statement with line="$1"
  local line="$1"
  local n=${#line} i=0 c c3 instr=''
  while [ "$i" -lt "$n" ]; do
    c="${line:$i:1}"
    if [ -n "$_mlstate" ]; then
      c3="${line:$i:3}"
      if [ "$_mlstate" = basic ] && [ "$c3" = '"""' ]; then
        _mlstate=''; i=$((i+3)); continue
      fi
      if [ "$_mlstate" = literal ] && [ "$c3" = "'''" ]; then
        _mlstate=''; i=$((i+3)); continue
      fi
      if [ "$_mlstate" = basic ] && [ "$c" = '\' ]; then i=$((i+2)); continue; fi
      i=$((i+1)); continue
    fi
    if [ -n "$instr" ]; then
      if [ "$instr" = basic ]; then
        if [ "$c" = '\' ]; then i=$((i+2)); continue; fi
        [ "$c" = '"' ] && instr=''
      else
        [ "$c" = "'" ] && instr=''
      fi
      i=$((i+1)); continue
    fi
    c3="${line:$i:3}"
    if [ "$c3" = '"""' ]; then _mlstate=basic; i=$((i+3)); continue; fi
    if [ "$c3" = "'''" ]; then _mlstate=literal; i=$((i+3)); continue; fi
    case "$c" in
      '#') return 0 ;;
      '"') instr=basic ;;
      "'") instr=literal ;;
      '[') _depth=$((_depth+1)) ;;
      ']') [ "$_depth" -gt 0 ] && _depth=$((_depth-1)) ;;
    esac
    i=$((i+1))
  done
  return 0
}

_trim() {
  local s="$1"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

_key_of() {
  local l k
  l=$(_trim "$1")
  case "$l" in
    '#'*|'') printf ''; return ;;
    *=*) ;;
    *) printf ''; return ;;
  esac
  k=$(_trim "${l%%=*}")
  k="${k#\"}"; k="${k%\"}"
  k="${k#\'}"; k="${k%\'}"
  printf '%s' "$k"
}

_val_of() {
  local l="$1"
  case "$l" in
    *=*) printf '%s' "$(_trim "${l#*=}")" ;;
    *) printf '' ;;
  esac
}

_in_list() {
  local needle="$1"; shift
  local x
  for x in $*; do
    [ "$x" = "$needle" ] && return 0
  done
  return 1
}

# Top-level keys that must be replaced in place
TARGET_KEYS='model model_provider forced_login_method model_reasoning_effort model_catalog_json'

# Level A: would shadow or hijack the target configuration
DEL_A='oss_provider openai_base_url preferred_auth_method'

# Level B: contradict the models.json declarations -> silent errors or 400
DEL_B='model_context_window model_auto_compact_token_limit model_auto_compact_token_limit_scope base_instructions model_instructions_file compact_prompt experimental_compact_prompt_file service_tier model_verbosity model_reasoning_summary plan_mode_reasoning_effort experimental_use_unified_exec_tool'

# Level C: warn only
WARN_KEYS='review_model experimental_thread_config_endpoint experimental_thread_store_endpoint experimental_thread_store'

target_value_for() {
  case "$1" in
    model)                   printf '%s' "\"$MODEL_SLUG\"" ;;
    model_provider)          printf '%s' "\"$PROVIDER_ID\"" ;;
    forced_login_method)     printf '%s' '"api"' ;;
    model_reasoning_effort)  printf '%s' '"high"' ;;
    model_catalog_json)      printf '%s' "\"$CATALOG_VALUE\"" ;;
  esac
}

# Deletion reasons (for the report), matching the $DEL_A/$DEL_B comments in codex-setup.ps1
del_why() {
  case "$1" in
    oss_provider)                        printf 'another provider selector that would route requests elsewhere' ;;
    openai_base_url)                     printf 'global base_url override that would hijack requests' ;;
    preferred_auth_method)             printf 'removed by newer Codex (unrecognized-key startup warning); also forces OpenAI API-key auth on the desktop app' ;;
    model_context_window)                printf 'overrides the context window declared by models.json; when too large, auto-compact never triggers and the API errors mid-run' ;;
    model_auto_compact_token_limit)      printf 'overrides the auto-compact timing' ;;
    model_auto_compact_token_limit_scope) printf 'overrides the auto-compact timing' ;;
    base_instructions)                   printf 'overrides the base_instructions of models.json' ;;
    model_instructions_file)             printf 'overrides the base_instructions of models.json' ;;
    compact_prompt)                      printf 'overrides the context-compaction prompt' ;;
    experimental_compact_prompt_file)    printf 'overrides the context-compaction prompt' ;;
    service_tier)                        printf 'stale value gets sent as an API parameter, possibly causing 400' ;;
    model_verbosity)                     printf 'stale value may exceed what the model supports' ;;
    model_reasoning_summary)             printf 'models.json declares default_reasoning_summary=none; a stale value would emit reasoning.summary' ;;
    plan_mode_reasoning_effort)          printf 'may be a level the catalog does not declare' ;;
    experimental_use_unified_exec_tool)  printf 'conflicts with shell_type=shell_command in models.json' ;;
    *)                                   printf 'conflicts with the target configuration' ;;
  esac
}

truncate_val() {
  local v="$1"
  if [ "${#v}" -gt 58 ]; then printf '%s...' "${v:0:58}"; else printf '%s' "$v"; fi
}

# Value of a `key = value` assignment line (first line only, quotes stripped),
# used to compare a top-level assignment against script constants and
# manifest-recorded values.
assignment_value() {
  local v=${1%%$'\n'*}
  v=${v#*=}
  v=$(_trim "$v")
  case "$v" in
    \"*\") v=${v#\"}; v=${v%\"} ;;
    \'*\') v=${v#\'}; v=${v%\'} ;;
  esac
  printf '%s' "$v"
}

# Rewrite (or append) one key=value line in the install manifest. Fast-path
# switches use it to keep model_slug/catalog_value in sync with the files on
# disk: restore only deletes the catalog when catalog_value says the script
# wrote one.
manifest_set() {
  local kv="$1" k tmpm
  k="${kv%%=*}"
  tmpm="$MANIFEST.tmp"
  { grep -v "^$k=" "$MANIFEST" 2>/dev/null; printf '%s\n' "$kv"; } > "$tmpm" && mv "$tmpm" "$MANIFEST"
}

# Whether VALUE (already backslash->slash and lowercased) names the file this
# script writes: this run's path, or the path the manifest recorded at pin time.
# The two differ when CODEX_HOME changed shape since the pin ("~/.codex/..."
# written by the default path vs an absolute one) or across the sh/ps1 variants.
catalog_is_script_owned() {
  local v="$1" prev="$2" want
  want=$(printf '%s' "$CATALOG_VALUE" | tr '\\' '/' | tr '[:upper:]' '[:lower:]')
  [ "$v" = "$want" ] && return 0
  if [ -n "$prev" ] && [ "$prev" != '__legacy__' ]; then
    want=$(printf '%s' "$prev" | tr '\\' '/' | tr '[:upper:]' '[:lower:]')
    [ "$v" = "$want" ] && return 0
  fi
  return 1
}

# Print the complete top-level assignment for KEY (first line plus any
# multi-line continuation) from FILE; prints nothing when the key is absent.
# Keep-mode switches use it to restore the model area from the backup and to
# read the current config for pin detection.
snapshot_key() {
  local file="$1" want="$2" l i=0 n=0 t
  # a first install on a machine without a config.toml leaves no backup config;
  # that means the key did not exist before the install, not an error
  [ -f "$file" ] || return 0
  local lines=()
  while IFS= read -r l || [ -n "$l" ]; do
    lines[$n]="${l%$'\r'}"; n=$((n+1))
  done < "$file"
  _depth=0; _mlstate=''
  while [ "$i" -lt "$n" ]; do
    l="${lines[$i]-}"
    if [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; then
      _scan_line "$l"; i=$((i+1)); continue
    fi
    t=$(_trim "$l")
    case "$t" in '['*) return 0 ;; esac
    if [ "$(_key_of "$l")" = "$want" ]; then
      printf '%s\n' "$l"
      _scan_line "$l"; i=$((i+1))
      while { [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; } && [ "$i" -lt "$n" ]; do
        printf '%s\n' "${lines[$i]-}"
        _scan_line "${lines[$i]-}"; i=$((i+1))
      done
      return 0
    fi
    _scan_line "$l"; i=$((i+1))
  done
  return 0
}

# ---------------------------------------------------------------- fast path: switch model only

# When the backup looks as expected, the model and model_catalog_json keys in
# the top-level area of config.toml are rewritten: pin mode writes the selected
# slug and catalog, keep mode (only when the config still carries a pin from an
# earlier run) restores both lines to their pre-install state (undoing a pin and
# catalog written by that run, while a model line the user had before installing
# comes back); a keep rerun with nothing to undo leaves the model area alone;
# everything else (base_url, the result of the previous surgery, ...) stays
# untouched.
switch_model_only() {
  local keep_model='' keep_catalog='' prev_catalog='' keep_undo=0
  # keep mode: undo an earlier pin only when this config still carries it -
  # model_catalog_json names the script-written catalog file (this run's path or
  # the one the manifest recorded at pin time), or the model line still holds the
  # slug the manifest recorded for the last pin. The manifest alone cannot decide:
  # keep mode shipped in v1.3.0 recorded model_slug=__keep__ while leaving the pin
  # behind, so a rerun must still recognize that state from the config itself. A
  # backup config that itself references the script catalog predates this
  # install's pin, so it never triggers an undo. prev_catalog tells whether the
  # script owns the catalog file: a missing manifest, or a manifest without that
  # line, predates the ownership record - the same reading as restore (the script
  # wrote the catalog).
  if [ "$IS_KEEP" -eq 1 ]; then
    local prev_slug=''
    if [ -f "$MANIFEST" ]; then
      prev_slug=$(sed -n 's/^model_slug=//p' "$MANIFEST" 2>/dev/null | head -n 1)
      if grep -q '^catalog_value=' "$MANIFEST" 2>/dev/null; then
        prev_catalog=$(sed -n 's/^catalog_value=//p' "$MANIFEST" 2>/dev/null | head -n 1)
      else
        prev_catalog='__legacy__'
      fi
    else
      prev_catalog='__legacy__'
    fi
    local script_pin=0 cur_catalog='' cur_model='' cur_value=''
    cur_catalog=$(snapshot_key "$CONFIG_PATH" model_catalog_json)
    if [ -n "$cur_catalog" ]; then
      cur_value=$(assignment_value "$cur_catalog" | tr '\\' '/' | tr '[:upper:]' '[:lower:]')
      if catalog_is_script_owned "$cur_value" "$prev_catalog"; then script_pin=1; fi
    fi
    if [ "$script_pin" -eq 0 ] && [ -n "$prev_slug" ] && [ "$prev_slug" != "$MODEL_SLUG" ]; then
      cur_model=$(snapshot_key "$CONFIG_PATH" model)
      if [ -n "$cur_model" ]; then
        cur_value=$(assignment_value "$cur_model" | tr '[:upper:]' '[:lower:]')
        if [ "$cur_value" = "$(printf '%s' "$prev_slug" | tr '[:upper:]' '[:lower:]')" ]; then script_pin=1; fi
      fi
    fi
    if [ "$script_pin" -eq 1 ]; then
      local backup_catalog='' backup_value=''
      backup_catalog=$(snapshot_key "$BACKUP_CONFIG" model_catalog_json)
      if [ -n "$backup_catalog" ]; then
        backup_value=$(assignment_value "$backup_catalog" | tr '\\' '/' | tr '[:upper:]' '[:lower:]')
        if catalog_is_script_owned "$backup_value" "$prev_catalog"; then script_pin=0; fi
      fi
    fi
    if [ "$script_pin" -eq 1 ]; then
      keep_undo=1
      keep_model=$(snapshot_key "$BACKUP_CONFIG" model)
      keep_catalog=$(snapshot_key "$BACKUP_CONFIG" model_catalog_json)
    fi
  fi
  if [ "$IS_KEEP" -eq 1 ]; then
    head1 'Leaving the model choice to Codex (keep mode)'
    if [ "$keep_undo" -eq 1 ]; then
      dim 'Backup from this script detected; the model/model_catalog_json lines go back to their'
      dim 'pre-install state (an earlier pin and the script-written catalog are removed), and the'
      dim 'script-owned provider block is synced (name/wire_api; base_url only when baked in).'
    else
      dim 'Backup from this script detected; this config carries no script-written model pin,'
      dim 'so the model area stays as it is; only the script-owned provider block is synced'
      dim '(name/wire_api; base_url only when baked in).'
    fi
  else
    head1 "Switching default model -> $MODEL_SLUG"
    dim 'Backup from this script detected; refreshing the model catalog, switching the model field,'
    dim 'and syncing the script-owned provider block (name/wire_api; base_url only when baked in).'
  fi

  local nlines=0 i=0 l l2 trimmed k is_header hdr nv ml
  local lines=() out=() nout=0 replaced=0 catalog_replaced=0 in_leading=1
  local cur_sec='' prov_synced=''
  # only the web-console variant carries a base URL; interactive re-runs keep the existing line
  local sync_base_url=''
  [ -n "$BAKED_BASE_URL" ] && sync_base_url="${BAKED_BASE_URL%/}"
  # surgery: pin mode always rewrites the model area; keep mode only when an
  # earlier pin is there to undo (otherwise those lines pass through untouched)
  local surgery=0
  if [ "$IS_KEEP" -eq 0 ] || [ "$keep_undo" -eq 1 ]; then surgery=1; fi
  while IFS= read -r l || [ -n "$l" ]; do
    l="${l%$'\r'}"   # normalize CRLF configs to LF before processing
    lines[$nlines]="$l"; nlines=$((nlines+1))
  done < "$CONFIG_PATH"

  _depth=0; _mlstate=''
  while [ "$i" -lt "$nlines" ]; do
    l="${lines[$i]-}"
    if [ "$in_leading" -eq 0 ]; then
      # inside sections: keep the scan state accurate so real headers are recognized
      if [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; then
        _scan_line "$l"
        out[$nout]="$l"; nout=$((nout+1)); i=$((i+1)); continue
      fi
      trimmed=$(_trim "$l")
      case "$trimmed" in
        '['*)
          hdr="$trimmed"
          hdr="${hdr%%]*}"
          hdr="${hdr#[}"
          hdr=$(_trim "$hdr")
          hdr=$(printf '%s' "$hdr" | tr -d '"'"'")
          cur_sec="$hdr"
          _scan_line "$l"
          out[$nout]="$l"; nout=$((nout+1)); i=$((i+1)); continue
          ;;
      esac
      # the provider block is script-owned (same rule as the catalog file): refresh
      # name/wire_api constants, and base_url when this run has one baked in - this
      # is what upgrades a block written by an older script version (e.g. Chinese name)
      if [ "$cur_sec" = "model_providers.$PROVIDER_ID" ]; then
        k=$(_key_of "$l")
        nv=''
        case "$k" in
          name)     nv='"Proxy429 Local Proxy"' ;;
          base_url) [ -n "$sync_base_url" ] && nv="\"$sync_base_url\"" ;;
          wire_api) nv='"responses"' ;;
        esac
        if [ -n "$nv" ]; then
          # swallow a theoretical multi-line value before writing the replacement
          _scan_line "$l"; i=$((i+1))
          while { [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; } && [ "$i" -lt "$nlines" ]; do
            _scan_line "${lines[$i]-}"; i=$((i+1))
          done
          [ "$trimmed" != "$k = $nv" ] && prov_synced="$prov_synced $k"
          out[$nout]="$k = $nv"; nout=$((nout+1))
          continue
        fi
      fi
      _scan_line "$l"
      out[$nout]="$l"; nout=$((nout+1)); i=$((i+1)); continue
    fi
    # continuation lines of multi-line strings/arrays pass through without key parsing
    if [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; then
      _scan_line "$l"
      out[$nout]="$l"; nout=$((nout+1)); i=$((i+1)); continue
    fi
    trimmed=$(_trim "$l")
    is_header=0
    case "$trimmed" in '['*) is_header=1 ;; esac
    if [ "$is_header" -eq 1 ]; then
      # top-level area ended without seeing the managed keys -> insert them before the
      # first header (pin: the chosen values; keep: only what the backup had there)
      if [ "$IS_KEEP" -eq 0 ] && { [ "$replaced" -eq 0 ] || [ "$catalog_replaced" -eq 0 ]; }; then
        if [ "$replaced" -eq 0 ]; then
          out[$nout]="model = \"$MODEL_SLUG\""; nout=$((nout+1))
          replaced=1
        fi
        if [ "$catalog_replaced" -eq 0 ]; then
          out[$nout]="model_catalog_json = \"$CATALOG_VALUE\""; nout=$((nout+1))
          catalog_replaced=1
        fi
        out[$nout]=''; nout=$((nout+1))
      elif [ "$keep_undo" -eq 1 ]; then
        ml=''
        if [ "$replaced" -eq 0 ] && [ -n "$keep_model" ]; then
          while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_model"
          replaced=1; ml=1
        fi
        if [ "$catalog_replaced" -eq 0 ] && [ -n "$keep_catalog" ]; then
          while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_catalog"
          catalog_replaced=1; ml=1
        fi
        [ -n "$ml" ] && { out[$nout]=''; nout=$((nout+1)); }
      fi
      in_leading=0
      out[$nout]="$l"; nout=$((nout+1)); i=$((i+1)); continue
    fi
    k=$(_key_of "$l")
    if [ "$k" = model ] && [ "$surgery" -eq 1 ]; then
      # swallow the complete assignment (could theoretically be a multi-line string),
      # then write the pin value or, in keep mode, whatever the backup had there
      _scan_line "$l"; i=$((i+1))
      while { [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; } && [ "$i" -lt "$nlines" ]; do
        _scan_line "${lines[$i]-}"; i=$((i+1))
      done
      if [ "$IS_KEEP" -eq 1 ]; then
        if [ -n "$keep_model" ]; then
          while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_model"
        fi
      else
        out[$nout]="model = \"$MODEL_SLUG\""; nout=$((nout+1))
      fi
      replaced=1
      continue
    fi
    if [ "$k" = model_catalog_json ] && [ "$surgery" -eq 1 ]; then
      # pin mode: script-owned (same rule as the catalog file), normalize to the
      # current catalog path; keep mode: restore the backup's line (or none)
      _scan_line "$l"; i=$((i+1))
      while { [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; } && [ "$i" -lt "$nlines" ]; do
        _scan_line "${lines[$i]-}"; i=$((i+1))
      done
      if [ "$IS_KEEP" -eq 1 ]; then
        if [ -n "$keep_catalog" ]; then
          while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_catalog"
        fi
      else
        out[$nout]="model_catalog_json = \"$CATALOG_VALUE\""; nout=$((nout+1))
      fi
      catalog_replaced=1
      continue
    fi
    _scan_line "$l"
    out[$nout]="$l"; nout=$((nout+1)); i=$((i+1))
  done
  if [ "$IS_KEEP" -eq 0 ]; then
    if [ "$replaced" -eq 0 ]; then
      out[$nout]="model = \"$MODEL_SLUG\""; nout=$((nout+1))
    fi
    if [ "$catalog_replaced" -eq 0 ]; then
      out[$nout]="model_catalog_json = \"$CATALOG_VALUE\""; nout=$((nout+1))
    fi
  elif [ "$keep_undo" -eq 1 ]; then
    if [ "$replaced" -eq 0 ] && [ -n "$keep_model" ]; then
      while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_model"
    fi
    if [ "$catalog_replaced" -eq 0 ] && [ -n "$keep_catalog" ]; then
      while IFS= read -r l2 || [ -n "$l2" ]; do out[$nout]="$l2"; nout=$((nout+1)); done <<< "$keep_catalog"
    fi
  fi

  local tmp="$CONFIG_PATH.proxy429-tmp.$$"
  : > "$tmp" || die "Cannot write temporary file: $tmp"
  i=0
  while [ "$i" -lt "$nout" ]; do
    printf '%s\n' "${out[$i]}" >> "$tmp"
    i=$((i+1))
  done

  local tmp_models=''
  if [ "$IS_KEEP" -eq 0 ]; then
    tmp_models="$MODELS_PATH.proxy429-tmp.$$"
    write_models_json "$tmp_models" || {
      rm -f "$tmp" "$tmp_models"
      die "Cannot write temporary file: $tmp_models"
    }
  fi

  local py
  py=$(find_python)
  if [ -n "$py" ]; then
    # tomllib needs Python 3.11+; rc=3 means no tomllib, skip the parse check.
    # $IS_KEEP: 1 = keep mode (no pin written; an earlier pin, when there was
    # one, has been restored away); the file still has to parse.
    if "$py" - "$tmp" "$IS_KEEP" "$MODEL_SLUG" <<'PYTOML' 2>/dev/null
import sys
try:
    import tomllib
except ImportError:
    sys.exit(3)
with open(sys.argv[1],'rb') as f:
    c=tomllib.load(f)
if sys.argv[2] != '1':
    assert c.get('model')==sys.argv[3], 'model was not written correctly'
    assert c.get('model_catalog_json'), 'model_catalog_json missing'
PYTOML
    then
      :
    else
      rc=$?
      if [ "$rc" -ne 3 ]; then
        rm -f "$tmp" "$tmp_models"
        die 'The updated config.toml failed TOML validation; aborted (the original file was not modified).'
      fi
    fi
  fi

  if [ "$IS_KEEP" -eq 0 ]; then
    check_models_json "$py" "$tmp_models" || {
      rm -f "$tmp" "$tmp_models"
      die "The generated models.json failed validation (missing model $MODEL_SLUG); aborted (the original files were not modified)."
    }
  fi

  # the new catalog is a superset of the current one, so write it first: if the
  # config.toml write then fails, previously chosen models still resolve
  if [ "$IS_KEEP" -eq 0 ]; then
    mv "$tmp_models" "$MODELS_PATH" || { rm -f "$tmp"; die 'Failed to write models.json'; }
  fi
  mv "$tmp" "$CONFIG_PATH" || die 'Failed to write config.toml'
  # record the new state; keep mode now owns no catalog file, so when an earlier
  # pin wrote one and the restored config no longer references it, delete it and
  # clear the manifest (otherwise leave the sticky catalog_value alone)
  manifest_set "model_slug=$MODEL_SLUG"
  local catalog_removed=0
  if [ "$IS_KEEP" -eq 0 ]; then
    manifest_set "catalog_value=$CATALOG_VALUE"
  elif [ "$keep_undo" -eq 1 ] && [ -n "$prev_catalog" ] && [ -f "$MODELS_PATH" ] && ! grep -qF "$CATALOG_FILENAME" "$CONFIG_PATH" 2>/dev/null; then
    rm -f "$MODELS_PATH" && manifest_set "catalog_value=" && catalog_removed=1
  fi
  if [ "$IS_KEEP" -eq 1 ]; then
    if [ "$keep_undo" -eq 1 ]; then
      if [ -n "$keep_model" ]; then
        ok "Restored the model line this config had before the script's first install (an earlier pin is gone)"
      else
        ok 'No model pin (an earlier pin is gone; Codex chooses its own model)'
      fi
      if [ -n "$keep_catalog" ]; then
        ok 'Restored the pre-install model_catalog_json line (its file is left untouched)'
      fi
      if [ "$catalog_removed" -eq 1 ]; then
        ok "Removed the script-written model catalog ($CATALOG_FILENAME)"
      fi
    else
      ok 'Model area left as it was (no script-written pin in this config; nothing to undo)'
    fi
  else
    ok "Refreshed $CATALOG_FILENAME (this file is rewritten by the script; manual edits are overwritten)"
    ok "config.toml updated: model = \"$MODEL_SLUG\" + model_catalog_json"
  fi
  [ -n "$prov_synced" ] && ok "Synced [model_providers.$PROVIDER_ID]:$prov_synced"

  # ---- proxy check (same 503 trap as install; the base_url was recorded in the install manifest)
  BASE_URL="$(sed -n 's/^base_url=//p' "$MANIFEST" 2>/dev/null | head -n 1)"
  check_proxy_for_loopback

  info ''
  warn 'Restart Codex for this to take effect (config.toml is only read at startup)'
  info ''
  info 'How to verify:'
  if [ "$IS_KEEP" -eq 1 ]; then
    info "  - the Codex CLI startup banner shows Codex's own model choice (nothing pinned: a model line in the config wins, otherwise the built-in default or the first entry of a model catalog)"
    info '  - the proxy Logs tab shows a [route] line for that model name (add a gpt-* route pattern if it misses)'
  else
    info "  - the Codex CLI startup banner shows model: $MODEL_SLUG"
    info '  - the proxy web console Status tab shows an in-flight stream whose API column reads [translate]'
  fi
  info ''
  dim 'Run this script again to switch models (1/2/3/4) or restore the default config (9).'
  exit 0
}

# ---------------------------------------------------------------- proxy check / auto-fix

# Codex's HTTP stack honors the system/environment proxy but ignores its
# exception list (verified on Windows and macOS alike: with the system proxy
# on, a base_url pointing at 127.0.0.1 gets sent to the proxy server -> 503,
# and this proxy sees nothing). The only bypass Codex (reqwest) honors is the
# NO_PROXY/no_proxy environment variable.
# Windows (ps1) writes a user-level variable. On macOS the equivalent that
# reaches GUI apps (the ChatGPT desktop app's bundled codex) is the launchd
# environment: launchctl setenv covers apps and terminal windows launched
# afterwards, and a tiny per-user LaunchAgent re-applies it at every login.
# Linux has no user-scope mechanism covering every session type, so there we
# only detect and advise.

LOOPBACK_NO_PROXY='localhost,127.0.0.1,::1'
LAUNCHAGENT_LABEL='com.proxy429.noproxy'

# rc 0 when $1 (a NO_PROXY-style comma list) already bypasses loopback
_np_covers_loopback() {
  local np="$1" e oldifs="$IFS" rc=1
  IFS=','
  for e in $np; do
    e=$(_trim "$e")
    case "$e" in
      '127.0.0.1'|'localhost'|'::1'|'*') rc=0 ;;
    esac
  done
  IFS="$oldifs"
  return "$rc"
}

# $1 = existing comma list (may be empty); print it with the missing loopback
# entries appended (never clobbers what the user already has)
_np_merge_loopback() {
  local new="$1" e oldifs="$IFS"
  new="${new%,}"
  IFS=','
  for e in $LOOPBACK_NO_PROXY; do
    case ",$new," in
      *",$e,"*) ;;
      *) new="${new:+$new,}$e" ;;
    esac
  done
  IFS="$oldifs"
  printf '%s' "$new"
}

# Content of the per-user LaunchAgent re-applying the loopback merge at every
# login (the fix then survives logout/reboot; deleting the file undoes it).
_print_launchagent_plist() {
  cat <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.proxy429.noproxy</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>for v in NO_PROXY no_proxy; do cur="$(launchctl getenv "$v")"; for h in localhost 127.0.0.1 ::1; do case ",$cur," in *",$h,"*) ;; *) cur="${cur:+$cur,}$h" ;; esac; done; launchctl setenv "$v" "$cur"; done</string>
  </array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
PLIST
}

# macOS: write NO_PROXY/no_proxy into the launchd environment (immediate, for
# apps and terminal windows launched afterwards) + install the login item.
fix_noproxy_macos() {
  local cur new plist domain
  cur="$(launchctl getenv NO_PROXY 2>/dev/null)"
  new="$(_np_merge_loopback "$cur")"
  if launchctl setenv NO_PROXY "$new" 2>/dev/null && launchctl setenv no_proxy "$new" 2>/dev/null; then
    ok "launchd environment now has NO_PROXY = no_proxy = $new"
    dim '  (covers Codex launched afterwards: GUI apps like the ChatGPT desktop app, and new terminal windows)'
  else
    warn 'launchctl setenv failed; set NO_PROXY manually instead:'
    info '    export NO_PROXY="localhost,127.0.0.1,::1"'
    info '  (add it to ~/.zshrc / ~/.bashrc to persist; restart Codex afterwards)'
    return 1
  fi

  [ -d "$HOME/Library/LaunchAgents" ] || mkdir -p "$HOME/Library/LaunchAgents" 2>/dev/null
  plist="$HOME/Library/LaunchAgents/$LAUNCHAGENT_LABEL.plist"
  if ! _print_launchagent_plist > "$plist" 2>/dev/null; then
    warn "Could not write $plist; the setenv above still holds until logout"
    return 0
  fi
  domain="gui/$(id -u 2>/dev/null)"
  launchctl bootout "$domain/$LAUNCHAGENT_LABEL" 2>/dev/null
  if launchctl bootstrap "$domain" "$plist" 2>/dev/null || launchctl load -w "$plist" 2>/dev/null; then
    ok "Login item installed ($plist): re-applies NO_PROXY at every login"
  else
    warn "Wrote $plist but could not load it; the setenv above still holds until logout"
    dim "  (load it later by hand: launchctl load -w '$plist')"
  fi
  dim "  (undo: launchctl bootout $domain/$LAUNCHAGENT_LABEL; rm '$plist'; launchctl unsetenv NO_PROXY; launchctl unsetenv no_proxy)"
}

check_proxy_for_loopback() {
  case "$BASE_URL" in
    http://127.*|http://localhost*|http://\[::1\]*|https://127.*|https://localhost*|https://\[::1\]*) ;;
    *) return 0 ;;
  esac
  [ "${PROXY429_SKIP_PROXY_FIX:-}" = '1' ] && return 0   # escape hatch for automated tests

  local v val src=''
  for v in https_proxy HTTPS_PROXY http_proxy HTTP_PROXY all_proxy ALL_PROXY; do
    val="${!v:-}"
    if [ -n "$val" ]; then src="environment variable $v=$val"; break; fi
  done
  if [ -z "$src" ] && command -v scutil >/dev/null 2>&1; then
    if scutil --proxy 2>/dev/null | grep -qE 'HTTPEnable : 1|HTTPSEnable : 1'; then
      src='macOS system proxy (enabled in Network settings)'
    fi
  fi
  [ -z "$src" ] && return 0

  # macOS: GUI apps (and new terminals) inherit the launchd environment, so it
  # - not this script's own env - decides whether Codex can be hijacked.
  if [ "$(uname 2>/dev/null)" = 'Darwin' ] && command -v launchctl >/dev/null 2>&1; then
    local ld_np=''
    ld_np="$(launchctl getenv NO_PROXY 2>/dev/null)"
    if _np_covers_loopback "$ld_np"; then
      ok "launchd environment NO_PROXY ($ld_np) already bypasses the proxy for loopback"
      if ! _np_covers_loopback "${NO_PROXY:-${no_proxy:-}}"; then
        dim '  (this terminal session lacks NO_PROXY - open a new terminal window, or export it by hand)'
      fi
      return 0
    fi
    warn "A proxy is enabled ($src), but the launchd environment does not exclude loopback addresses"
    info '  Codex follows the proxy and ignores its exception list, so requests for 127.0.0.1'
    info '  would be handed to the proxy server -> 503, and this proxy sees nothing. Fixing it now:'
    fix_noproxy_macos
    return 0
  fi

  # Linux & others: no user-scope env mechanism covers every session type -
  # detect and advise only, never touch the user's environment.
  if _np_covers_loopback "${NO_PROXY:-${no_proxy:-}}"; then
    ok 'NO_PROXY already covers loopback addresses; proxies will not intercept this proxy'
    return 0
  fi
  warn "A proxy is enabled ($src), but NO_PROXY does not exclude loopback addresses"
  info '  Codex would hand requests for 127.0.0.1 to the proxy server -> 503, and this proxy sees nothing.'
  info '  Fix (applies to Codex started afterwards):'
  info '    export NO_PROXY="localhost,127.0.0.1,::1"'
  info '  Add it to your shell profile (~/.zshrc / ~/.bashrc) to persist; restart Codex afterwards.'
}

# ---------------------------------------------------------------- install (first run)

do_install() {
  # keep mode: never write a model pin or a catalog entry point - only the
  # provider wiring (mirrors the Claude Code keep semantics)
  local TK="$TARGET_KEYS"
  if [ "$IS_KEEP" -eq 1 ]; then
    head1 "First-time installation (model: leave Codex's own choice alone)"
    TK='model_provider forced_login_method model_reasoning_effort'
  else
    head1 "First-time installation (target model: $MODEL_SLUG)"
  fi

  # ---- proxy address (the real upstream key lives in the proxy config; no API key needed here)

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant: the address is baked in for the current config; skip the prompt
    BASE_URL="$BAKED_BASE_URL"
  else
    info ''
    dim 'Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)'
    BASE_URL=''
    read_tty BASE_URL "base_url [default $DEFAULT_BASE_URL]: "
    [ -z "$BASE_URL" ] && BASE_URL="$DEFAULT_BASE_URL"
  fi
  while [ "${BASE_URL%/}" != "$BASE_URL" ]; do BASE_URL="${BASE_URL%/}"; done
  case "$BASE_URL" in
    http://*|https://*) ;;
    *) die 'base_url must start with http:// or https://; exiting (no files were modified).' ;;
  esac
  case "$BASE_URL" in
    *'"'*) die 'base_url must not contain double quotes.' ;;
  esac

  # ---- backup

  mkdir -p "$BACKUP_DIR" || die "Cannot create backup directory: $BACKUP_DIR"

  ORIG_EXISTED=1
  if [ -f "$CONFIG_PATH" ]; then
    cp "$CONFIG_PATH" "$BACKUP_CONFIG" || die 'Failed to back up config.toml'
    ok "Backed up config.toml -> $BACKUP_CONFIG"
  else
    ORIG_EXISTED=0
    warn 'config.toml does not exist; a new one will be created'
  fi

  # ---- read the original file

  NLINES=0
  LINES=()
  if [ "$ORIG_EXISTED" -eq 1 ]; then
    while IFS= read -r __l || [ -n "$__l" ]; do
      __l="${__l%$'\r'}"   # normalize CRLF configs to LF before processing
      LINES[$NLINES]="$__l"; NLINES=$((NLINES+1))
    done < "$CONFIG_PATH"
  fi

  OUT=()
  NOUT=0
  INS_AT=0
  REPORT=()
  NREPORT=0
  SEEN=' '

  out_add() { OUT[$NOUT]="$1"; NOUT=$((NOUT+1)); }
  rep_add() { REPORT[$NREPORT]="$1"; NREPORT=$((NREPORT+1)); }

  IDX=0
  consume_block() {
    # swallow one complete assignment (including multi-line arrays/strings) starting at IDX, advancing IDX
    while [ "$IDX" -lt "$NLINES" ]; do
      _scan_line "${LINES[$IDX]-}"
      IDX=$((IDX+1))
      if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then break; fi
    done
  }

  _depth=0
  _mlstate=''
  CUR_SECTION=''
  SKIP_SECTION=0

  while [ "$IDX" -lt "$NLINES" ]; do
    line="${LINES[$IDX]-}"
    trimmed=$(_trim "$line")

    # a leading [ is a section header only at bracket depth 0 outside multi-line strings
    is_header=0
    if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      case "$trimmed" in '['*) is_header=1 ;; esac
    fi

    if [ "$is_header" -eq 1 ]; then
      hdr="$trimmed"
      hdr="${hdr%%]*}"
      hdr="${hdr#[}"
      hdr=$(_trim "$hdr")
      hdr=$(printf '%s' "$hdr" | tr -d '"'"'")
      CUR_SECTION="$hdr"
      SKIP_SECTION=0

      case "$hdr" in
        "model_providers.$PROVIDER_ID"|"model_providers.$PROVIDER_ID".*)
          SKIP_SECTION=1
          rep_add "Removed old [$hdr] (will be rewritten with the new settings)"
          ;;
        profiles|profiles.*)
          rep_add "Kept [$hdr] (note: when activated via --profile it overrides the top-level model/model_provider)"
          ;;
      esac

      _scan_line "$line"
      IDX=$((IDX+1))
      [ "$SKIP_SECTION" -eq 0 ] && out_add "$line"
      continue
    fi

    if [ -n "$CUR_SECTION" ]; then
      # ---- inside a section
      if [ "$SKIP_SECTION" -eq 1 ]; then
        _scan_line "$line"; IDX=$((IDX+1)); continue
      fi
      k=$(_key_of "$line")
      if [ "$k" = 'wire_api' ]; then
        v=$(_val_of "$trimmed")
        case "$v" in
          '"chat"'*|"'chat'"*)
            indent="${line%%[![:space:]]*}"
            out_add "${indent}wire_api = \"responses\""
            rep_add "Fixed wire_api of [$CUR_SECTION]: \"chat\" -> \"responses\" (chat would prevent Codex from starting)"
            _scan_line "$line"; IDX=$((IDX+1)); continue
            ;;
        esac
      fi
      out_add "$line"
      _scan_line "$line"
      IDX=$((IDX+1))
      continue
    fi

    # ---- top-level area

    k=$(_key_of "$line")

    if [ -n "$k" ] && _in_list "$k" $TK; then
      oldv=$(_val_of "$trimmed")
      newv=$(target_value_for "$k")
      consume_block
      out_add "$k = $newv"
      INS_AT=$NOUT
      SEEN="$SEEN$k "
      if [ "$oldv" != "$newv" ]; then
        rep_add "Rewrote $k: $(truncate_val "$oldv") -> $newv"
      fi
      continue
    fi

    if [ -n "$k" ] && _in_list "$k" $DEL_A; then
      oldv=$(_val_of "$trimmed")
      consume_block
      rep_add "Removed $k = $(truncate_val "$oldv")  <- $(del_why "$k")"
      continue
    fi

    if [ -n "$k" ] && _in_list "$k" $DEL_B; then
      oldv=$(_val_of "$trimmed")
      consume_block
      rep_add "Removed $k = $(truncate_val "$oldv")  <- $(del_why "$k")"
      continue
    fi

    if [ -n "$k" ] && _in_list "$k" $WARN_KEYS; then
      rep_add "Kept $k (note: may cause fallback metadata or be overridden by remote config)"
    fi

    out_add "$line"
    _scan_line "$line"
    # do not record the insertion point on a line that opens a multi-line
    # string/array: inserting in the middle of a half-written assignment
    # produces invalid TOML
    if [ -n "$k" ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then INS_AT=$NOUT; fi
    IDX=$((IDX+1))
  done

  # missing target keys are inserted after the last top-level key (before the first section header)
  MISSING=''
  for k in $TK; do
    case "$SEEN" in
      *" $k "*) ;;
      *) MISSING="$MISSING$k " ;;
    esac
  done

  # ---- write back (tmp first, validate, then mv: atomic)

  TMP_CONFIG="$CONFIG_PATH.proxy429-tmp.$$"
  : > "$TMP_CONFIG" || die "Cannot write temporary file: $TMP_CONFIG"

  i=0
  while [ "$i" -lt "$NOUT" ]; do
    if [ "$i" -eq "$INS_AT" ] && [ -n "$MISSING" ]; then
      for k in $MISSING; do
        printf '%s = %s\n' "$k" "$(target_value_for "$k")" >> "$TMP_CONFIG"
      done
      MISSING=''
      # add a blank line when a section header follows, so these keys do not look like they belong to that section
      case "$(_trim "${OUT[$i]}")" in
        '['*) printf '\n' >> "$TMP_CONFIG" ;;
      esac
    fi
    printf '%s\n' "${OUT[$i]}" >> "$TMP_CONFIG"
    i=$((i+1))
  done
  if [ -n "$MISSING" ]; then
    for k in $MISSING; do
      printf '%s = %s\n' "$k" "$(target_value_for "$k")" >> "$TMP_CONFIG"
    done
  fi

  {
    printf '\n[model_providers.%s]\n' "$PROVIDER_ID"
    printf 'name = "Proxy429 Local Proxy"\n'
    printf 'base_url = "%s"\n' "$BASE_URL"
    printf 'wire_api = "responses"\n'
    printf 'experimental_bearer_token = "%s"\n' "$BEARER_TOKEN"
  } >> "$TMP_CONFIG"

  # ---- write the model catalog (keep mode: no catalog at all - with a catalog
  # configured but no top-level model, Codex adopts the catalog's first entry
  # as the default model, the opposite of leaving the choice alone)

  TMP_MODELS=''
  if [ "$IS_KEEP" -eq 0 ]; then
    TMP_MODELS="$MODELS_PATH.proxy429-tmp.$$"
    write_models_json "$TMP_MODELS" || {
      rm -f "$TMP_MODELS" "$TMP_CONFIG"
      die "Cannot write temporary file: $TMP_MODELS"
    }
  fi

  # ---- validate

  PY=$(find_python)

  VALIDATED_JSON=0
  if [ "$IS_KEEP" -eq 0 ]; then
    check_models_json "$PY" "$TMP_MODELS" || {
      rm -f "$TMP_MODELS" "$TMP_CONFIG"
      die "The generated models.json failed validation (missing model $MODEL_SLUG); aborted (the original files were not modified)."
    }
    VALIDATED_JSON=$MODELS_JSON_PARSED
  fi

  # duplicate-key self-check: duplicate top-level TOML keys would prevent Codex from starting at all
  _depth=0; _mlstate=''; IN_LEADING=1; DUPSEEN=' '
  while IFS= read -r l || [ -n "$l" ]; do
    t=$(_trim "$l")
    if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      case "$t" in '['*) IN_LEADING=0 ;; esac
    fi
    if [ "$IN_LEADING" -eq 1 ]; then
      kk=$(_key_of "$l")
      if [ -n "$kk" ]; then
        case "$DUPSEEN" in
          *" $kk "*)
            rm -f "$TMP_MODELS" "$TMP_CONFIG"
            die "The generated config.toml contains a duplicate top-level key: $kk
Aborted; the original file is untouched. Backup is at: $BACKUP_DIR"
            ;;
        esac
        DUPSEEN="$DUPSEEN$kk "
      fi
    fi
    _scan_line "$l"
  done < "$TMP_CONFIG"

  VALIDATED_TOML=0
  if [ -n "$PY" ]; then
    # tomllib needs Python 3.11+; it also catches duplicate keys.
    # $IS_KEEP: 1 = keep mode, no model pin and no catalog are expected (an old
    # pin already present in the file was deliberately left in place)
    if "$PY" - "$TMP_CONFIG" "$IS_KEEP" <<'PYTOML' 2>/dev/null
import sys
try:
    import tomllib
except ImportError:
    sys.exit(3)
with open(sys.argv[1],'rb') as f:
    c=tomllib.load(f)
assert c.get('model_provider'), 'model_provider missing'
if sys.argv[2] != '1':
    assert c.get('model'), 'model missing'
    assert c.get('model_catalog_json'), 'model_catalog_json missing'
assert 'proxy429' in c.get('model_providers',{}), 'model_providers.proxy429 missing'
PYTOML
    then
      VALIDATED_TOML=1
    else
      rc=$?
      if [ "$rc" -ne 3 ]; then
        rm -f "$TMP_MODELS" "$TMP_CONFIG"
        die "The generated config.toml failed TOML validation (possibly duplicate keys); aborted.
The original file was not modified; backup is at: $BACKUP_DIR"
      fi
    fi
  fi

  # ---- write to disk

  # the new catalog is a superset of the current one, so write it first: if the
  # config.toml write then fails, previously chosen models still resolve
  if [ "$IS_KEEP" -eq 0 ]; then
    mv "$TMP_MODELS" "$MODELS_PATH" || die 'Failed to write models.json'
  fi
  mv "$TMP_CONFIG" "$CONFIG_PATH" || die 'Failed to write config.toml'

  {
    printf 'script_version=%s\n' "$SCRIPT_VERSION"
    printf 'installed_at=%s\n' "$(date '+%Y-%m-%d %H:%M:%S')"
    printf 'original_config_existed=%s\n' "$ORIG_EXISTED"
    if [ "$IS_KEEP" -eq 1 ]; then
      printf 'model_slug=%s\n' '__keep__'
      printf 'base_url=%s\n' "$BASE_URL"
      printf 'catalog_value=\n'
    else
      printf 'model_slug=%s\n' "$MODEL_SLUG"
      printf 'base_url=%s\n' "$BASE_URL"
      printf 'catalog_value=%s\n' "$CATALOG_VALUE"
    fi
    printf 'codex_home=%s\n' "$CODEX_HOME_DIR"
    printf -- '--- config.toml changes ---\n'
    i=0
    while [ "$i" -lt "$NREPORT" ]; do
      printf '%s\n' "${REPORT[$i]}"
      i=$((i+1))
    done
  } > "$MANIFEST" 2>/dev/null

  # ---- report

  if [ "$IS_KEEP" -eq 1 ]; then
    ok "Updated $CONFIG_PATH (no model pin and no catalog written; any existing model/model_catalog_json line stays as it was)"
  else
    ok "Wrote $MODELS_PATH (model catalog for the /model menu)"
    ok "Updated $CONFIG_PATH"
  fi

  if [ "$NREPORT" -gt 0 ]; then
    head1 "Changes to the existing config ($NREPORT total)"
    i=0
    while [ "$i" -lt "$NREPORT" ]; do
      printf '  - %s\n' "${REPORT[$i]}"
      i=$((i+1))
    done
  fi

  head1 'Configuration written'
  if [ "$IS_KEEP" -eq 1 ]; then
    cat <<EOF
  model_provider         = "$PROVIDER_ID"
  forced_login_method    = "api"
  model_reasoning_effort = "high"
  (no model pin and no model_catalog_json written: existing lines stay as
   they were; Codex sends its own model name unless one is already pinned)

  [model_providers.$PROVIDER_ID]
  base_url  = "$BASE_URL"
  wire_api  = "responses"
EOF
  else
    cat <<EOF
  model                  = "$MODEL_SLUG"
  model_provider         = "$PROVIDER_ID"
  forced_login_method    = "api"
  model_reasoning_effort = "high"
  model_catalog_json     = "$CATALOG_VALUE"

  [model_providers.$PROVIDER_ID]
  base_url  = "$BASE_URL"
  wire_api  = "responses"
EOF
  fi

  head1 'Validation'
  if [ "$IS_KEEP" -eq 1 ]; then
    dim '(models.json validation skipped: no catalog written in keep mode)'
  elif [ "$VALIDATED_JSON" -eq 1 ]; then ok 'models.json is valid JSON'
  else warn 'Python not found; models.json only got a basic check (grep for the model name)'; fi
  ok 'config.toml has no duplicate top-level keys'
  if [ "$VALIDATED_TOML" -eq 1 ]; then ok 'config.toml parses with Python tomllib'
  else dim '(TOML parse validation skipped: needs Python 3.11+; the duplicate-key self-check passed)'; fi

  # ---- proxy check (a hijacked loopback address means 503 with zero logs on this proxy)
  check_proxy_for_loopback

  info ''
  ok 'Installation complete.'
  info ''
  warn 'Restart Codex for this to take effect (config.toml and the model catalog are only read at startup)'
  info ''
  info 'How to verify:'
  if [ "$IS_KEEP" -eq 1 ]; then
    info "  - the Codex CLI startup banner shows Codex's own model choice (nothing pinned: a model line in the config wins, otherwise the built-in default or the first entry of a model catalog)"
    info '  - the proxy Logs tab shows a [route] line for that model name (add a gpt-* route pattern if it misses)'
  else
    info "  - the Codex CLI startup banner shows model: $MODEL_SLUG"
    info '  - the proxy web console Status tab shows an in-flight stream whose API column reads [translate]'
  fi
  info ''
  if [ "$IS_KEEP" -eq 0 ]; then
    dim 'If the Codex log shows "fallback model metadata" or "Unknown model",'
    dim 'the model catalog was not loaded - please re-run this script.'
  fi
  dim 'If Codex reports 503 and the proxy console shows no request at all, a system/environment proxy hijacked 127.0.0.1:'
  dim 'make sure the NO_PROXY environment variable contains 127.0.0.1 (see the check output above), then restart Codex.'
  info ''
  dim 'The real upstream key lives in the proxy config routes.api; nothing to fill in on the Codex side. Use /model to switch reasoning effort.'
  dim 'Run this script again to switch models (1/2/3/4) or restore the default config (9).'
}

# ---------------------------------------------------------------- menu + preflight

main() {
  head1 "Codex <-> Proxy429 one-click setup  v$SCRIPT_VERSION"
  dim "Codex directory: $CODEX_HOME_DIR"

  # The .codex directory is the only hard prerequisite (every file we touch
  # lives in it); no client heuristics - any client creates this directory on first run
  [ -d "$CODEX_HOME_DIR" ] || die "Codex config directory not found:
  $CODEX_HOME_DIR
Please install and run Codex CLI / the ChatGPT desktop app / the VS Code Codex
extension once (the first run creates this directory), or set the CODEX_HOME
environment variable and retry:
  - Codex CLI:           npm install -g @openai/codex
  - ChatGPT desktop app: https://chatgpt.com/download"

  if [ "$BAKED_MODEL" = '__restore__' ]; then
    # web-console variant (restore): skip the menu and go straight to restore
    do_restore
  fi
  if [ -n "$BAKED_MODEL" ]; then
    # web-console variant: the model was chosen on the page and baked in; skip the menu
    MODEL_SLUG="$BAKED_MODEL"
    if [ "$MODEL_SLUG" = '__keep__' ]; then
      ok "Target model (set by the web-console variant): Codex's own choice (nothing pinned)"
    else
      ok "Target model (set by the web-console variant): $MODEL_SLUG"
    fi
  else
    info ''
    info 'Choose an action:'
    info '  1. Use gpt-5-codex (matches the gpt-5* route in the proxy config template)'
    info '  2. Use claude-fable-5 (adaptive thinking on by default)'
    info '  3. Custom model name (takes part in proxy route matching and the thinking lookup)'
    info '  4. Leave the model choice to Codex (no model pin; re-running over a config that still carries an earlier pin undoes that pin + catalog; Codex sends its built-in default model name, e.g. gpt-6.2-sol, or the model line this config had before the install; match it with a gpt-* route pattern)'
    info '  9. Restore the default Codex config (remove everything this script wrote)'
    info ''

    CHOICE=''
    ATTEMPT=0
    while :; do
      read_tty CHOICE 'Enter 1 / 2 / 3 / 4 / 9: '
      case "$CHOICE" in
        1|2|3|4|9) break ;;
      esac
      ATTEMPT=$((ATTEMPT+1))
      [ "$ATTEMPT" -ge 3 ] && die 'Invalid choice; exiting (no files were modified).'
      warn 'Invalid input; please enter 1, 2, 3, 4 or 9.'
    done

    case "$CHOICE" in
      1) MODEL_SLUG='gpt-5-codex' ;;
      2) MODEL_SLUG='claude-fable-5' ;;
      3) read_tty MODEL_SLUG 'Enter a model name (matched against the proxy routes patterns): ' ;;
      4) MODEL_SLUG='__keep__' ;;
      9) do_restore ;;
    esac
  fi

  case "$MODEL_SLUG" in
    ''|*'"'*|*"'"*|*'\\'*) die 'Invalid model name (empty, or contains quotes/backslashes).' ;;
  esac
  if [ "$MODEL_SLUG" = '__keep__' ]; then IS_KEEP=1; fi

  if [ -d "$BACKUP_DIR" ]; then
    # backup exists -> this script installed before. Verify the files look as
    # expected first, then take the fast path; on any mismatch, abort and touch nothing.
    PROBLEMS=''
    PREV_KEEP=0
    if [ -f "$MANIFEST" ]; then
      grep -q '^model_slug=__keep__$' "$MANIFEST" 2>/dev/null && PREV_KEEP=1
    fi
    # a missing catalog is normal only when the previous install kept the model
    # (keep writes no catalog file); a pin install always leaves one behind, so
    # its absence - even on a keep run - means the config references a missing
    # catalog and the fast path must not proceed
    if [ ! -f "$MODELS_PATH" ] && [ "$PREV_KEEP" -eq 0 ]; then
      PROBLEMS="$PROBLEMS
  - missing $MODELS_PATH"
    fi
    if [ ! -f "$CONFIG_PATH" ]; then
      PROBLEMS="$PROBLEMS
  - missing $CONFIG_PATH"
    else
      grep -q "^\[model_providers\.$PROVIDER_ID\]" "$CONFIG_PATH" 2>/dev/null || PROBLEMS="$PROBLEMS
  - $CONFIG_PATH is missing [model_providers.$PROVIDER_ID]"
    fi

    if [ -n "$PROBLEMS" ]; then
      die "The backup directory $BACKUP_DIR exists,
but the current configuration does not match what this script expects: $PROBLEMS

To avoid damaging your files and the backup, this run was aborted; nothing was modified.

Suggested fixes (either one):
  a) re-run this script and choose 9 to restore the default config, then re-run and choose 1/2/3/4 to install;
  b) inspect and delete the abnormal files listed above yourself (and delete
     $BACKUP_DIR as well if you are sure the backup is useless), then re-run this script."
    fi

    switch_model_only
  fi

  # keep mode does not need (and must not touch) a catalog file
  if [ -f "$MODELS_PATH" ] && [ "$IS_KEEP" -eq 0 ]; then
    die "Found an existing file:
  $MODELS_PATH

It was not written by this script (this script's backup directory $BACKUP_DIR was not found).
This script needs to create that file. Please delete (or move) it yourself and re-run:
  rm '$MODELS_PATH'"
  fi

  do_install
}

main
exit 0
}
