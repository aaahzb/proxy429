#!/usr/bin/env bash
# Codex <-> Proxy429 one-click setup (macOS / Linux)
#
# Usage:
#   bash ./codex-setup.sh
#   (usually without saving to disk: the web console Config tab gives you
#     bash <(curl -fsSL <proxy-address>/__codexsetup.sh?...)
#   with the address and the context-window settings baked in for the current
#   config - the install runs without prompts)
#
# The script has exactly two actions:
#   1. Write the proxy config (Codex keeps its own built-in model names)
#   2. Restore the pre-install state
#
# Install rebuilds config.toml from scratch as a fresh Codex install plus this
# script's provider wiring:
#   - only permission settings (approval_policy, sandbox_mode, ...), project
#     trust sections ([projects.*]) and the Windows sandbox mode survive;
#   - model pins, catalogs, other model providers (deepseek, ...) and
#     client-state sections ([tui], [desktop], [plugins.*], [mcp_servers.*],
#     [marketplaces.*], [features], ...) are dropped;
#   - no model is written: Codex chooses its own built-in model names;
#   - the bundled model catalog is read from the installed Codex
#     (`codex debug models --bundled`), copied to proxy429-models.json and
#     pointed at by model_catalog_json. Every entry gets
#     use_responses_lite = false and supports_search_tool = true, so Codex
#     declares its native Responses web_search tool instead of the
#     standalone /alpha/search path. Model names, personalities, tool mode
#     and context windows stay exactly as this Codex release ships them;
#   - model_context_window and model_auto_compact_token_limit come from the
#     console's shared context-window / compact-threshold row (defaults 262144
#     tokens and 95% -> floor(262144 * 95 / 100) = 249036).
# Chat history (sessions, sqlite state) is never touched. The file before each
# rerun's rewrite is snapshotted to backup-proxy429/config.toml.prev.
#
# The first install records a manifest in backup-proxy429/manifest.txt; the
# restore action puts config.toml back exactly as it was before the first
# install (or deletes it if it did not exist), deletes the catalog this script
# wrote, puts a quarantined models.json or user catalog back and deletes the
# backup directory.
#
# Same logic as codex-setup.ps1 (Windows). Structure follows DeepSeek's official
# codex-deepseek-setup script: backup/restore + surgical config.toml rewrite +
# atomic writes, plus a loopback NO_PROXY auto-fix when a system proxy would
# hijack 127.0.0.1 (macOS: launchd environment + login item; Linux: detect and
# advise only). This proxy does not verify the token (the real upstream key is
# injected by the matching route's api field), so there is no API-key prompt,
# only a placeholder.

set -uo pipefail

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='2.1.0'
PROVIDER_ID='proxy429'
DEFAULT_BASE_URL='http://127.0.0.1:8081/v1'
BACKUP_DIRNAME='backup-proxy429'
CATALOG_FILENAME='proxy429-models.json'   # script-owned catalog
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it

# Fallback model names, used only when the installed Codex cannot dump its own
# bundled catalog. The normal path copies that catalog, so model names,
# personalities, tool modes and windows always match the installed release.
BUILTIN_MODELS='gpt-6.2-sol gpt-6.2-astra gpt-6-astra gpt-6.1-sol gpt-6.1-terra gpt-6-sol gpt-6-luna gpt-5.6-sol gpt-5.6-terra gpt-5.6-luna gpt-5.5'

# Shared context-window defaults (the console bakes the user's values in).
DEFAULT_CTX='262144'
DEFAULT_COMPACT='95'

# The command shown on the web console Config tab fetches a baked variant from
# this proxy: these empty strings get replaced with real values (replacement
# anchors, do not change the format). A non-empty address skips the prompt, so
# paste-and-run works. BAKED_ACTION = restore goes straight to restore; the
# other legal value (or empty) is install.
BAKED_BASE_URL=''
BAKED_CONTEXT_WINDOW=''
BAKED_COMPACT_PERCENT=''
BAKED_ACTION=''

BASE_URL=''               # asked at install time or baked in
CTX_WINDOW="$DEFAULT_CTX"
COMPACT_PERCENT="$DEFAULT_COMPACT"
AUTO_COMPACT_LIMIT=0      # floor(CTX_WINDOW * COMPACT_PERCENT / 100)
ORIG_EXISTED=1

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

_valid_int_range() {
  case "$1" in
    ''|*[!0-9]*) return 1 ;;
  esac
  [ ${#1} -le 7 ] || return 1
  [ "$1" -ge "$2" ] && [ "$1" -le "$3" ]
}

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
resolve_window() {
  CTX_WINDOW="$DEFAULT_CTX"
  COMPACT_PERCENT="$DEFAULT_COMPACT"
  if [ -n "$BAKED_CONTEXT_WINDOW" ]; then
    _valid_int_range "$BAKED_CONTEXT_WINDOW" 4096 2000000 \
      || die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
    CTX_WINDOW="$BAKED_CONTEXT_WINDOW"
  fi
  if [ -n "$BAKED_COMPACT_PERCENT" ]; then
    _valid_int_range "$BAKED_COMPACT_PERCENT" 1 99 \
      || die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
    COMPACT_PERCENT="$BAKED_COMPACT_PERCENT"
  fi
  AUTO_COMPACT_LIMIT=$(( CTX_WINDOW * COMPACT_PERCENT / 100 ))
  dim "Context window $CTX_WINDOW, compact at $COMPACT_PERCENT% -> model_auto_compact_token_limit=$AUTO_COMPACT_LIMIT"
}

# ---------------------------------------------------------------- paths

CODEX_HOME_DIR="${CODEX_HOME:-$HOME/.codex}"
CONFIG_PATH="$CODEX_HOME_DIR/config.toml"
MODELS_PATH="$CODEX_HOME_DIR/$CATALOG_FILENAME"
CATALOG_VALUE="${MODELS_PATH//\\//}"   # TOML strings treat backslash as an escape
CATALOG_SOURCE=''
BACKUP_DIR="$CODEX_HOME_DIR/$BACKUP_DIRNAME"
BACKUP_CONFIG="$BACKUP_DIR/config.toml"
MANIFEST="$BACKUP_DIR/manifest.txt"

find_python() {
  local cand
  for cand in python3 python; do
    if command -v "$cand" >/dev/null 2>&1; then printf '%s' "$cand"; return 0; fi
  done
  printf ''
}

# Rewrite (or append) one key=value line in the install manifest. A rerun uses
# it to keep model_slug/catalog_value/base_url in sync with the files on disk:
# restore only deletes the legacy catalog when catalog_value says the script
# wrote one.
manifest_set() {
  local kv="$1" k tmpm
  k="${kv%%=*}"
  tmpm="$MANIFEST.tmp.$$"
  { grep -v "^$k=" "$MANIFEST" 2>/dev/null; printf '%s\n' "$kv"; } > "$tmpm" && mv "$tmpm" "$MANIFEST"
}

# ---------------------------------------------------------------- model catalog

# Fallback entry used only when `codex debug models --bundled` is unavailable.
# tool_mode / multi_agent_version keep the desktop app's code-mode surface;
# use_responses_lite = false lets Codex emit the hosted Responses web_search
# tool that this proxy translates to the upstream's native search.
_catalog_entry() {
  local slug="$1" prio="$2"
  printf '{"slug":"%s","display_name":"%s","description":"Served via Proxy429 local proxy.","base_instructions":"You are Codex, a coding agent.","default_reasoning_level":"high","supported_reasoning_levels":[{"effort":"none","description":"Disable thinking"},{"effort":"low","description":"Light reasoning"},{"effort":"medium","description":"Medium reasoning"},{"effort":"high","description":"Deep reasoning for complex problems"},{"effort":"max","description":"Maximum reasoning depth"}],"shell_type":"shell_command","apply_patch_tool_type":"freeform","minimal_client_version":"0.144.0","visibility":"list","supported_in_api":true,"priority":%d,"supports_reasoning_summaries":true,"default_reasoning_summary":"none","support_verbosity":false,"truncation_policy":{"mode":"tokens","limit":10000},"supports_parallel_tool_calls":false,"supports_image_detail_original":false,"context_window":%d,"max_context_window":%d,"effective_context_window_percent":%d,"experimental_supported_tools":[],"input_modalities":["text","image"],"tool_mode":"code_mode_only","multi_agent_version":"v2","use_responses_lite":false,"supports_search_tool":true}' \
    "$slug" "$slug" "$prio" "$CTX_WINDOW" "$CTX_WINDOW" "$COMPACT_PERCENT"
}

# Copy the catalog shipped with the installed Codex and flip the two fields
# this proxy needs. Responses Lite accepts client-executed tool schemas only
# (core/src/tools/spec_plan.rs returns no hosted specs when it is on), so
# use_responses_lite must be false for Codex to declare web_search.
write_catalog() {
  local dump="$MODELS_PATH.codex-dump" tmp="$MODELS_PATH.tmp.$$"
  local codex_bin='' py='' first=1 slug prio=1
  CATALOG_SOURCE=''
  if command -v codex >/dev/null 2>&1; then
    codex_bin=$(command -v codex)
    if "$codex_bin" debug models --bundled > "$dump" 2>/dev/null && [ -s "$dump" ] \
       && grep -q '"models"' "$dump" && grep -q '"slug"' "$dump" \
       && grep -q '"supports_search_tool"' "$dump"; then
      sed -e 's/"use_responses_lite":true/"use_responses_lite":false/g' \
          -e 's/"use_responses_lite": true/"use_responses_lite": false/g' \
          -e 's/"supports_search_tool":false/"supports_search_tool":true/g' \
          -e 's/"supports_search_tool": false/"supports_search_tool": true/g' \
          "$dump" > "$tmp"
      if [ -s "$tmp" ]; then
        py=$(find_python)
        if [ -z "$py" ] || "$py" -c 'import json,sys; json.load(open(sys.argv[1]))' "$tmp" 2>/dev/null; then
          mv -f "$tmp" "$MODELS_PATH" || { rm -f "$tmp" "$dump"; return 1; }
          rm -f "$dump"
          CATALOG_SOURCE='the installed Codex bundled catalog (use_responses_lite=false)'
          return 0
        fi
      fi
      rm -f "$tmp"
    fi
    rm -f "$dump"
  fi

  {
    printf '{"models":['
    for slug in $BUILTIN_MODELS; do
      [ "$first" -eq 1 ] || printf ','
      first=0
      _catalog_entry "$slug" "$prio"
      prio=$((prio+1))
    done
    printf ']}\n'
  } > "$tmp" || { rm -f "$tmp"; return 1; }
  mv -f "$tmp" "$MODELS_PATH" || { rm -f "$tmp"; return 1; }
  CATALOG_SOURCE='the built-in fallback model list'
  return 0
}

# ---------------------------------------------------------------- restore (action 2)

do_restore() {
  head1 'Restore the pre-install Codex config (remove proxy429 settings)'
  [ -d "$BACKUP_DIR" ] || die "Backup directory not found:
  $BACKUP_DIR
Nothing to restore - this script was probably never installed, or was already restored."

  local had_config=1
  if [ -f "$MANIFEST" ] && grep -q '^original_config_existed=0$' "$MANIFEST" 2>/dev/null; then
    had_config=0
  fi

  # Delete the catalog this script wrote. An older keep version recorded an
  # empty catalog_value and wrote none; its catalog (if any) belongs to the
  # user and must survive. Manifests without the line predate the field and
  # keep the historical delete behavior.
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
    info "     ${C_DIM}(an older keep install wrote no catalog, so this file belongs to the user)${C_RST}"
  fi
  local restore_parked_catalog=0
  if [ -f "$BACKUP_DIR/$CATALOG_FILENAME.user" ]; then
    restore_parked_catalog=1
    info "  $n. Restore $CATALOG_FILENAME"; n=$((n+1))
    info "     ${C_DIM}(the install parked the user's file in $BACKUP_DIR/$CATALOG_FILENAME.user)${C_RST}"
  fi
  local restore_user_models=0
  if [ -f "$BACKUP_DIR/models.json" ]; then
    restore_user_models=1
    info "  $n. Restore models.json"; n=$((n+1))
    info "     ${C_DIM}(moved aside by the install/rerun: $BACKUP_DIR/models.json -> $CODEX_HOME_DIR/models.json)${C_RST}"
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
    # Write beside the target and rename over it: a workspace folder synced by a client (Synology
    # Drive and friends) can replay a truncate-and-stream copy as the previous or a half file.
    local restore_tmp="$CONFIG_PATH.restore-tmp.$$"
    cp "$BACKUP_CONFIG" "$restore_tmp" && mv -f "$restore_tmp" "$CONFIG_PATH" || { rm -f "$restore_tmp"; die 'Failed to restore config.toml'; }
    cmp -s "$BACKUP_CONFIG" "$CONFIG_PATH" || die 'config.toml does not match the backup after the restore; a folder-sync client may have replayed the old file - wait for it to settle and retry.'
    ok 'config.toml restored'
  else
    rm -f "$CONFIG_PATH"
    ok 'config.toml deleted (it did not exist before installation)'
  fi
  if [ "$drop_catalog" -eq 1 ]; then
    ok "$CATALOG_FILENAME deleted"
  else
    ok "$CATALOG_FILENAME left untouched (an older keep install wrote no catalog; this file belongs to the user)"
  fi
  if [ "$restore_parked_catalog" -eq 1 ]; then
    mv "$BACKUP_DIR/$CATALOG_FILENAME.user" "$MODELS_PATH" || die "Failed to restore $CATALOG_FILENAME"
    ok "$CATALOG_FILENAME restored (the install had parked the user's file)"
  fi
  if [ "$restore_user_models" -eq 1 ]; then
    mv "$BACKUP_DIR/models.json" "$CODEX_HOME_DIR/models.json" || die 'Failed to restore models.json'
    ok 'models.json restored (the install had moved it aside)'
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

# Print a TOML value with its inline comment removed: the first '#' outside a
# quoted string ends the value (TOML semantics), e.g. `"http://x" # laptop`.
_strip_inline_comment() {
  local s="$1"
  local out='' instr='' ch i=0 n=${#s}
  while [ "$i" -lt "$n" ]; do
    ch=${s:i:1}
    if [ -n "$instr" ]; then
      out="$out$ch"
      if [ "$instr" = '"' ] && [ "$ch" = '\' ]; then
        i=$((i+1)); out="$out${s:i:1}"
      elif [ "$ch" = "$instr" ]; then
        instr=''
      fi
    else
      case "$ch" in
        '"'|"'") instr="$ch"; out="$out$ch" ;;
        '#') break ;;
        *) out="$out$ch" ;;
      esac
    fi
    i=$((i+1))
  done
  _trim "$out"
}

_in_list() {
  local needle="$1"; shift
  local x
  for x in $*; do
    [ "$x" = "$needle" ] && return 0
  done
  return 1
}

# ---------------------------------------------------------------- rebuild: fresh Codex install + proxy wiring

# The install rebuilds config.toml from scratch: a fresh Codex install plus
# this script's [model_providers.proxy429] wiring and the shared window
# settings. Only permission/trust settings survive (KEEP_TOP_KEYS and
# keep_section_wanted below).
KEEP_TOP_KEYS=' approval_policy approvals_reviewer sandbox_mode permission_profile '

# Top-level keys this rebuild owns and re-emits in its own fixed order; they
# are never reported as dropped.
REBUILT_TOP_KEYS=' model_provider forced_login_method model_context_window model_auto_compact_token_limit model_catalog_json '

# Sections carried over verbatim: project trust plus sandbox/permission config.
keep_section_wanted() {
  case "$1" in
    projects|projects.*|windows|windows.*|sandbox_workspace_write|sandbox_workspace_write.*|permissions|permissions.*|permission_profiles|permission_profiles.*) return 0 ;;
  esac
  return 1
}

brief_list() {
  local total=0 shown=0 out='' x
  for x in "$@"; do total=$((total+1)); done
  for x in "$@"; do
    shown=$((shown+1))
    [ "$shown" -le 8 ] || break
    out="${out:+$out, }$x"
  done
  [ "$total" -gt 8 ] && out="$out, ... ($((total-8)) more)"
  printf '%s' "$out"
}

# Print the base_url of [model_providers.<PROVIDER_ID>] in FILE, or nothing.
provider_base_url() {
  local file="$1" l t hdr in_sec=0 v='' first=1
  [ -f "$file" ] || return 0
  _depth=0; _mlstate=''
  while IFS= read -r l || [ -n "$l" ]; do
    if [ "$first" -eq 1 ]; then first=0; l="${l#$'\xef\xbb\xbf'}"; fi
    l="${l%$'\r'}"
    if [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; then _scan_line "$l"; continue; fi
    t=$(_trim "$l")
    case "$t" in
      '['*)
        hdr="$t"; hdr="${hdr%%]*}"; hdr="${hdr#[}"; hdr=$(_trim "$hdr"); hdr=$(printf '%s' "$hdr" | tr -d '"'"'")
        if [ "$hdr" = "model_providers.$PROVIDER_ID" ]; then in_sec=1; else in_sec=0; fi
        _scan_line "$l"; continue
        ;;
    esac
    if [ "$in_sec" -eq 1 ] && [ "$(_key_of "$l")" = base_url ]; then
      v=$(_strip_inline_comment "$(_val_of "$t")")
      v=$(printf '%s' "$v" | tr -d '"'"'")
      printf '%s' "$v"
      return 0
    fi
    _scan_line "$l"
  done < "$file"
  return 0
}

# build_keep_config SRC BASE_URL: fills KR_OUT (the rebuilt config.toml lines)
# and KR_REPORT (what was kept and what was dropped, one line per group).
build_keep_config() {
  local src="$1" base="$2"
  KR_OUT=(); KR_N=0
  KR_REPORT=(); KR_REPN=0
  local lines=() nlines=0 l t k hdr i=0 in_sec=0 capture=0
  local kept_top=() ntop=0 kept_sec=() nsec=0
  local dropped_top=() dropped_secs=() dx seen=0 nproj=0 nother=0 nrewritten=0

  if [ -f "$src" ]; then
    while IFS= read -r l || [ -n "$l" ]; do
      if [ "$nlines" -eq 0 ]; then l="${l#$'\xef\xbb\xbf'}"; fi
      l="${l%$'\r'}"; lines[$nlines]="$l"; nlines=$((nlines+1))
    done < "$src"
  fi

  _depth=0; _mlstate=''
  while [ "$i" -lt "$nlines" ]; do
    l="${lines[$i]-}"
    if [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; then
      if [ "$capture" -eq 1 ]; then
        if [ "$in_sec" -eq 1 ]; then kept_sec[$nsec]="$l"; nsec=$((nsec+1)); else kept_top[$ntop]="$l"; ntop=$((ntop+1)); fi
      fi
      _scan_line "$l"; i=$((i+1)); continue
    fi
    t=$(_trim "$l")
    case "$t" in
      '['*)
        hdr="$t"; hdr="${hdr%%]*}"; hdr="${hdr#[}"; hdr=$(_trim "$hdr"); hdr=$(printf '%s' "$hdr" | tr -d '"'"'")
        in_sec=1; capture=0
        case "$hdr" in
          "model_providers.$PROVIDER_ID"|"model_providers.$PROVIDER_ID".*)
            nrewritten=$((nrewritten+1))
            ;;
          *)
            if keep_section_wanted "$hdr"; then
              capture=1
              # drop the source's trailing blank lines: this rebuild writes its
              # own single separator, so a rerun stays byte-identical
              while [ "$nsec" -gt 0 ] && [ -z "${kept_sec[$((nsec-1))]}" ]; do nsec=$((nsec-1)); done
              if [ "$nsec" -gt 0 ]; then kept_sec[$nsec]=''; nsec=$((nsec+1)); fi
              kept_sec[$nsec]="$l"; nsec=$((nsec+1))
              case "$hdr" in projects|projects.*) nproj=$((nproj+1)) ;; *) nother=$((nother+1)) ;; esac
            else
              seen=0
              for dx in ${dropped_secs[@]+"${dropped_secs[@]}"}; do [ "$dx" = "$hdr" ] && { seen=1; break; }; done
              [ "$seen" -eq 0 ] && dropped_secs+=("$hdr")
            fi
            ;;
        esac
        _scan_line "$l"; i=$((i+1)); continue
        ;;
    esac
    if [ "$in_sec" -eq 1 ]; then
      if [ "$capture" -eq 1 ]; then kept_sec[$nsec]="$l"; nsec=$((nsec+1)); fi
      _scan_line "$l"; i=$((i+1)); continue
    fi
    k=$(_key_of "$l")
    if [ -z "$k" ]; then
      capture=0; _scan_line "$l"; i=$((i+1)); continue
    fi
    if _in_list "$k" $REBUILT_TOP_KEYS; then
      nrewritten=$((nrewritten+1)); capture=0; _scan_line "$l"; i=$((i+1)); continue
    fi
    if _in_list "$k" $KEEP_TOP_KEYS; then
      kept_top[$ntop]="$l"; ntop=$((ntop+1)); capture=1
      _scan_line "$l"; i=$((i+1)); continue
    fi
    capture=0
    seen=0
    for dx in ${dropped_top[@]+"${dropped_top[@]}"}; do [ "$dx" = "$k" ] && { seen=1; break; }; done
    [ "$seen" -eq 0 ] && dropped_top+=("$k")
    _scan_line "$l"; i=$((i+1))
  done
  while [ "$nsec" -gt 0 ] && [ -z "${kept_sec[$((nsec-1))]}" ]; do nsec=$((nsec-1)); done

  local n=0 kept_names='' x
  local kk=0
  while [ "$kk" -lt "$ntop" ]; do
    k=$(_key_of "${kept_top[$kk]}")
    if [ -n "$k" ]; then
      case " $kept_names " in *" $k "*) ;; *) kept_names="${kept_names:+$kept_names }$k" ;; esac
    fi
    kk=$((kk+1))
  done
  i=0; while [ "$i" -lt "$ntop" ]; do KR_OUT[$n]="${kept_top[$i]}"; n=$((n+1)); i=$((i+1)); done
  KR_OUT[$n]="model_provider = \"$PROVIDER_ID\""; n=$((n+1))
  KR_OUT[$n]='forced_login_method = "api"'; n=$((n+1))
  KR_OUT[$n]="model_context_window = $CTX_WINDOW"; n=$((n+1))
  KR_OUT[$n]="model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT"; n=$((n+1))
  KR_OUT[$n]="model_catalog_json = \"$CATALOG_VALUE\""; n=$((n+1))
  KR_OUT[$n]=''; n=$((n+1))
  KR_OUT[$n]="[model_providers.$PROVIDER_ID]"; n=$((n+1))
  KR_OUT[$n]='name = "Proxy429 Local Proxy"'; n=$((n+1))
  KR_OUT[$n]="base_url = \"$base\""; n=$((n+1))
  KR_OUT[$n]='wire_api = "responses"'; n=$((n+1))
  KR_OUT[$n]="experimental_bearer_token = \"$BEARER_TOKEN\""; n=$((n+1))
  if [ "$nsec" -gt 0 ]; then KR_OUT[$n]=''; n=$((n+1)); fi
  i=0; while [ "$i" -lt "$nsec" ]; do KR_OUT[$n]="${kept_sec[$i]}"; n=$((n+1)); i=$((i+1)); done
  KR_N=$n

  local kept_line='Kept permission/trust settings: none'
  if [ "$ntop" -gt 0 ] || [ "$nsec" -gt 0 ]; then
    kept_line="Kept permission/trust settings: ${kept_names:-none}; [projects.*] trust sections: $nproj; other permission sections: $nother"
  fi
  local drop_line='Dropped top-level keys: none'
  [ "${#dropped_top[@]}" -gt 0 ] && drop_line="Dropped top-level keys: $(brief_list "${dropped_top[@]}")"
  local drop_sec_line='Dropped sections: none'
  [ "${#dropped_secs[@]}" -gt 0 ] && drop_sec_line="Dropped sections: $(brief_list "${dropped_secs[@]}")"
  KR_REPORT[0]="Rebuilt config.toml from scratch (fresh Codex install + this script's provider wiring)"
  KR_REPORT[1]="$kept_line"
  KR_REPORT[2]="$drop_line"
  KR_REPORT[3]="$drop_sec_line"
  KR_REPORT[4]="Context window: $CTX_WINDOW tokens; auto-compact at $COMPACT_PERCENT% (model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT)"
  KR_REPN=5
  if [ "$nrewritten" -gt 0 ]; then
    KR_REPORT[KR_REPN]="Rewrote model_provider, the context-window keys and [model_providers.$PROVIDER_ID]"
    KR_REPN=$((KR_REPN+1))
  fi
}

# do_rebuild install|rerun: write the rebuilt config.toml and quarantine model
# catalogs. Mode install is the first install (the caller has already taken
# the pre-install backup and set ORIG_EXISTED); mode rerun snapshots the
# current file to config.toml.prev first.
do_rebuild() {
  local how="$1" base='' i rc=0
  case "$how" in install|rerun) ;; *) die "internal: unknown rebuild mode $how" ;; esac

  base="$BASE_URL"
  [ -z "$base" ] && base="$BAKED_BASE_URL"
  while [ -n "$base" ] && [ "${base%/}" != "$base" ]; do base="${base%/}"; done
  [ -z "$base" ] && base=$(provider_base_url "$CONFIG_PATH")
  if [ -z "$base" ] && [ -f "$MANIFEST" ]; then
    base=$(sed -n 's/^base_url=//p' "$MANIFEST" 2>/dev/null | head -n 1)
  fi
  [ -z "$base" ] && base="$DEFAULT_BASE_URL"
  case "$base" in
    http://*|https://*) ;;
    *) die 'base_url must start with http:// or https://; exiting (no files were modified).' ;;
  esac
  case "$base" in
    *'"'*) die 'base_url must not contain double quotes.' ;;
  esac
  BASE_URL="$base"

  if [ "$how" = 'rerun' ]; then
    head1 'Rebuilding config.toml (permissions kept; proxy wiring and window settings refreshed)'
    dim 'Only permission/trust settings and the proxy wiring survive; every model pin, catalog,'
    dim 'other provider and client-state section is dropped. Codex chooses its own model.'
  fi

  build_keep_config "$CONFIG_PATH" "$base"

  if [ "$how" = 'rerun' ]; then
    local prev_copy="$BACKUP_DIR/config.toml.prev"
    cp "$CONFIG_PATH" "$prev_copy.tmp.$$" && mv "$prev_copy.tmp.$$" "$prev_copy" || {
      rm -f "$prev_copy.tmp.$$"
      die "Cannot snapshot the current config to $prev_copy"
    }
  fi

  local tmp="$CONFIG_PATH.proxy429-tmp.$$"
  : > "$tmp" || die "Cannot write temporary file: $tmp"
  i=0
  while [ "$i" -lt "$KR_N" ]; do
    printf '%s\n' "${KR_OUT[$i]}" >> "$tmp"
    i=$((i+1))
  done

  local py
  py=$(find_python)
  if [ -n "$py" ]; then
    # tomllib needs Python 3.11+; rc=3 means no tomllib, skip the parse check
    if "$py" - "$tmp" "$CTX_WINDOW" "$AUTO_COMPACT_LIMIT" <<'PYTOML' 2>/dev/null
import sys
try:
    import tomllib
except ImportError:
    sys.exit(3)
with open(sys.argv[1],'rb') as f:
    c=tomllib.load(f)
assert c.get('model_provider')=='proxy429', 'model_provider missing'
assert 'proxy429' in c.get('model_providers',{}), 'model_providers.proxy429 missing'
assert c.get('model_context_window')==int(sys.argv[2]), 'model_context_window was not written correctly'
assert c.get('model_auto_compact_token_limit')==int(sys.argv[3]), 'model_auto_compact_token_limit was not written correctly'
assert not c.get('model'), 'a model pin must not survive a rebuild'
assert c.get('model_catalog_json'), 'model_catalog_json missing'
PYTOML
    then
      :
    else
      rc=$?
      if [ "$rc" -ne 3 ]; then
        rm -f "$tmp"
        die 'The rebuilt config.toml failed TOML validation; aborted (the original file was not modified).'
      fi
    fi
  fi
  mv "$tmp" "$CONFIG_PATH" || die 'Failed to write config.toml'

  # The catalog is script-owned. A file at this path left by a legacy keep
  # install (manifest catalog_value empty) or present on a first install
  # belongs to the user, so park it before writing ours; restore puts it back.
  local moved_user=0 moved_to='' owned_catalog=0 parked_catalog=''
  if [ -f "$MANIFEST" ] && grep -q '^catalog_value=.' "$MANIFEST" 2>/dev/null; then
    owned_catalog=1
  fi
  if [ "$owned_catalog" -eq 0 ] && [ -f "$MODELS_PATH" ]; then
    mkdir -p "$BACKUP_DIR" || die "Cannot create backup directory: $BACKUP_DIR"
    parked_catalog="$BACKUP_DIR/$CATALOG_FILENAME.user"
    if [ -e "$parked_catalog" ]; then
      local later=2
      while [ -e "$parked_catalog.later$later" ]; do later=$((later+1)); done
      parked_catalog="$parked_catalog.later$later"
    fi
    mv "$MODELS_PATH" "$parked_catalog" || die "Cannot quarantine $MODELS_PATH"
    KR_REPORT[KR_REPN]="Moved the old catalog ($CATALOG_FILENAME) to $parked_catalog"; KR_REPN=$((KR_REPN+1))
  fi
  write_catalog || die "Cannot write $MODELS_PATH"
  KR_REPORT[KR_REPN]="Wrote $CATALOG_FILENAME from $CATALOG_SOURCE (hosted web_search enabled)"; KR_REPN=$((KR_REPN+1))

  local user_models="$CODEX_HOME_DIR/models.json" moved_to=''
  if [ "$user_models" != "$MODELS_PATH" ] && [ -f "$user_models" ]; then
    mkdir -p "$BACKUP_DIR" || die "Cannot create backup directory: $BACKUP_DIR"
    # never overwrite the quarantined original: backup-proxy429/models.json is
    # the restore point, so a catalog that reappeared after an earlier install
    # is parked beside it instead of replacing it
    moved_to="$BACKUP_DIR/models.json"
    if [ -e "$moved_to" ]; then
      if cmp -s "$user_models" "$moved_to"; then
        rm -f "$user_models"
      else
        local later=2
        while [ -e "$moved_to.later$later" ]; do later=$((later+1)); done
        moved_to="$moved_to.later$later"
        mv "$user_models" "$moved_to" || die "Cannot quarantine $user_models"
      fi
    else
      mv "$user_models" "$moved_to" || die "Cannot quarantine $user_models"
    fi
    moved_user=1
  fi
  [ "$moved_user" -eq 1 ] && { KR_REPORT[KR_REPN]="Moved the old model catalog (models.json) to $moved_to"; KR_REPN=$((KR_REPN+1)); }

  if [ "$how" = 'install' ]; then
    {
      printf 'script_version=%s\n' "$SCRIPT_VERSION"
      printf 'installed_at=%s\n' "$(date '+%Y-%m-%d %H:%M:%S')"
      printf 'original_config_existed=%s\n' "$ORIG_EXISTED"
      printf 'model_slug=%s\n' '__keep__'
      printf 'base_url=%s\n' "$BASE_URL"
      printf 'catalog_value=%s\n' "$CATALOG_VALUE"
      printf 'codex_home=%s\n' "$CODEX_HOME_DIR"
      printf -- '--- config.toml changes ---\n'
      i=0; while [ "$i" -lt "$KR_REPN" ]; do printf '%s\n' "${KR_REPORT[$i]}"; i=$((i+1)); done
    } > "$MANIFEST" 2>/dev/null
  else
    [ -f "$MANIFEST" ] || printf 'model_slug=__keep__\n' > "$MANIFEST"
    manifest_set 'model_slug=__keep__'
    manifest_set "catalog_value=$CATALOG_VALUE"
    manifest_set "base_url=$BASE_URL"
  fi

  if [ "$how" = 'install' ]; then
    ok "Rebuilt $CONFIG_PATH as a fresh Codex config (permissions kept, Proxy429 wiring written)"
  else
    ok "Rebuilt $CONFIG_PATH as a fresh Codex config (permissions kept, Proxy429 wiring refreshed)"
  fi
  head1 'Changes to the existing config'
  i=0; while [ "$i" -lt "$KR_REPN" ]; do printf '  - %s\n' "${KR_REPORT[$i]}"; i=$((i+1)); done
  head1 'Configuration written'
  cat <<EOF
  model_provider = "$PROVIDER_ID"
  forced_login_method = "api"
  model_context_window = $CTX_WINDOW
  model_auto_compact_token_limit = $AUTO_COMPACT_LIMIT
  model_catalog_json = "$CATALOG_VALUE"
  (no model pin: Codex chooses its own built-in model names; the catalog is a
   copy of Codex's own bundled catalog with use_responses_lite = false, which
   makes the native web_search tool available to the model)

  [model_providers.$PROVIDER_ID]
  base_url  = "$BASE_URL"
  wire_api  = "responses"
EOF
  check_proxy_for_loopback

  info ''
  ok 'Done.'
  info ''
  warn 'Restart Codex for this to take effect - including the app-server daemon:'
  info '  codex app-server daemon restart'
  info '(a running Codex daemon keeps the old config in memory)'
  info ''
  info 'How to verify:'
  info "  - the Codex CLI starts normally and /model lists Codex's own built-in models"
  info '  - the proxy web console Status tab shows an in-flight stream whose API column reads [translate]'
  info ''
  dim 'Chat history and sessions are untouched. The previous config is kept in'
  dim "  $BACKUP_CONFIG (before the first install) and $BACKUP_DIR/config.toml.prev (before each later re-run)."
  dim 'Run this script again and choose 1 to refresh this config, or 2 to restore the pre-install config.'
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
  head1 'First-time installation (fresh Codex config + Proxy429 wiring)'

  # ---- proxy address (the real upstream key lives in the proxy config; no API key needed here)

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant: the address is baked in for the current config; skip the prompt
    BASE_URL="$BAKED_BASE_URL"
  else
    info ''
    dim 'Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)'
    BASE_URL=''
    read_tty BASE_URL "base_url [default $DEFAULT_BASE_URL]: "
    BASE_URL=$(_trim "$BASE_URL")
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
    # Atomic copy (tmp + rename) with read-back checks before and after the rename: a
    # folder-sync client can replay a truncate-and-stream copy as the previous or a half
    # file. On any mismatch the just-created backup directory is removed again - a retry
    # must redo the backup, not keep (and later restore) a torn file.
    local backup_tmp="$BACKUP_CONFIG.tmp.$$"
    if cp "$CONFIG_PATH" "$backup_tmp" && cmp -s "$CONFIG_PATH" "$backup_tmp" &&
       mv -f "$backup_tmp" "$BACKUP_CONFIG" && cmp -s "$CONFIG_PATH" "$BACKUP_CONFIG"; then
      ok "Backed up config.toml -> $BACKUP_CONFIG"
    else
      rm -f "$backup_tmp"
      rm -rf "$BACKUP_DIR"
      die 'The config.toml backup does not match its source; a folder-sync client may have replayed the file - wait for it to settle and retry.'
    fi
  else
    ORIG_EXISTED=0
    warn 'config.toml does not exist; a new one will be created'
  fi

  do_rebuild install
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

  if [ "$BAKED_ACTION" = 'restore' ]; then
    # web-console variant (restore): skip the menu and go straight to restore
    do_restore
  fi

  resolve_window

  if [ -z "$BAKED_BASE_URL" ] && [ -d "$BACKUP_DIR" ]; then
    info ''
    info 'Choose an action:'
    info '  1. Write the proxy config (Codex keeps its built-in model names)'
    info '  2. Restore the pre-install state'
    info ''

    local CHOICE='' ATTEMPT=0
    while :; do
      read_tty CHOICE 'Enter 1 / 2 [1]: '
      CHOICE=$(_trim "$CHOICE")
      [ -z "$CHOICE" ] && CHOICE=1
      case "$CHOICE" in
        1|2) break ;;
      esac
      ATTEMPT=$((ATTEMPT+1))
      [ "$ATTEMPT" -ge 3 ] && die 'Invalid choice; exiting (no files were modified).'
      warn 'Invalid input; please enter 1 or 2.'
    done
    [ "$CHOICE" = '2' ] && do_restore
  fi

  if [ -d "$BACKUP_DIR" ]; then
    # backup exists -> this script installed before. Verify the files look as
    # expected first, then refresh; on any mismatch, abort and touch nothing.
    PROBLEMS=''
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
  a) re-run this script and choose 2 to restore the pre-install config, then re-run and choose 1 to install;
  b) inspect and delete the abnormal files listed above yourself (and delete
     $BACKUP_DIR as well if you are sure the backup is useless), then re-run this script."
    fi

    do_rebuild rerun
    return 0
  fi

  do_install
}

main
exit 0
}
