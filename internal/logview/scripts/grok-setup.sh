#!/usr/bin/env bash
# Grok Build <-> Proxy429 one-click setup (macOS / Linux)
#
# Usage:
#   bash ./grok-setup.sh
#   (usually without saving to disk: the web console Grok section gives you
#     bash <(curl -fsSL <proxy-address>/__groksetup.sh?...)
#   with the address/model baked in for the current config - the install runs
#   without prompts; the restore variant asks for confirmation)
#
# Menu (interactive variant without baked parameters):
#   1 = use codex-fable (matches the codex-fable* route group in the shipped config template)
#   3 = custom model name (one representative name per routes pattern)
#   9 = restore the pre-install backup (discards edits made after installation)
#
# Same logic as grok-setup.ps1 (Windows): backup/restore + surgical config.toml
# rewrite (section-aware line scanner) + atomic write. The proxy does not
# verify the client token (each route's api field injects the real upstream
# key), so api_key is a placeholder and there is no key prompt.
#
# The written catalog entries carry:
#   - api_backend = "responses" (routed through the proxy's Responses listener)
#   - context_window (Grok defaults custom entries to 200,000 tokens without it)
#   - reasoning_efforts (without a menu Grok never sends reasoning.effort, so the
#     conversation shows no effort; the proxy echoes the effort back - the pinned
#     level when a route pin applies, else the client's selection)
#   - a separate "<default>-search" entry with supports_backend_search = true,
#     pointed to by [models] web_search, so Grok's hosted web_search runs through
#     the same route (the proxy translates it to the upstream's native search).
#
# The written config also carries [endpoints] models_base_url = <proxy>. Every
# model config inherits base_url from it - the built-in models, fetched models,
# and ids a future Grok Build version introduces that this script has never
# seen - so the native grok models keep hitting the proxy after client
# upgrades, with no re-run. The startup model-list fetch authenticates with
# XAI_API_KEY (any non-empty value works; the proxy does not verify it); with
# it unset the fetch fails and only the sectioned ids remain listed, so the
# script points that out.
#
# With the web console's "cache-friendly" option baked in (BAKED_CACHE_FRIENDLY=1),
# the script also makes two edits that keep the upstream prompt prefix cacheable,
# each rewriting its key in place when the table exists and appending the table
# otherwise. [compaction.pruning] retained = "after_request" stops requests below
# half the context window from replacing old tool results, so their cached prompt
# prefix survives across turns. [features] title_refresh = false disables the
# early-session title refresh (an exported GROK_TITLE_REFRESH outranks
# config.toml): that request replays the whole conversation without the tools
# list, so its prompt never matches the main conversation's cached prefix and
# pays full price for the history on every early turn. Without the
# option both tables are left untouched. A config that already defines either
# table implicitly (a top-level dotted key naming the table itself, or an inline
# table) cannot take an explicit table header; the script warns and skips that
# one edit instead of writing invalid TOML.

set -uo pipefail

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='1.4.0'
DEFAULT_BASE_URL='http://127.0.0.1:8081/v1'
BACKUP_DIRNAME='backup-proxy429'
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it
DEFAULT_MODEL='codex-fable'
EFFORTS_LINE='reasoning_efforts = ["low", "medium", "high", "xhigh", "max"]'
DEFAULT_EFFORT='high'

# The command shown on the web console fetches a baked variant from this proxy:
# these empty strings get replaced with real values (replacement anchors, do not
# change the format). Non-empty values skip the corresponding prompts, so
# paste-and-run works. BAKED_MODEL = __restore__ goes straight to restore;
# BAKED_CATALOG is a comma-separated model list (one representative name per
# routes pattern), all written as [model.<name>] entries; BAKED_SEARCH is
# "<entry>:<wire-model>" for the web_search entry.
BAKED_BASE_URL=''
BAKED_MODEL=''
BAKED_CATALOG=''
BAKED_SEARCH=''
BAKED_CONTEXT_WINDOW=''
BAKED_CACHE_FRIENDLY=''

MODEL_SLUG=''   # chosen from the menu or baked in
BASE_URL=''     # asked at install time or baked in

CONTEXT_WINDOW=262144
[ -n "$BAKED_CONTEXT_WINDOW" ] && CONTEXT_WINDOW="$BAKED_CONTEXT_WINDOW"

CACHE_FRIENDLY=0
[ "$BAKED_CACHE_FRIENDLY" = '1' ] && CACHE_FRIENDLY=1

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

# Asked in main and again in do_install when BASE_URL is still empty; keeping
# this one prompt in order preserves `printf '1\n<url>\n' | script` automation.
_ask_base_url() {
  info ''
  dim 'Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)'
  read_tty BASE_URL "base_url [default $DEFAULT_BASE_URL]: "
  [ -z "$BASE_URL" ] && BASE_URL="$DEFAULT_BASE_URL"
  return 0
}

# ---------------------------------------------------------------- paths

GROK_HOME_DIR="${GROK_HOME:-$HOME/.grok}"
CONFIG_PATH="$GROK_HOME_DIR/config.toml"
BACKUP_DIR="$GROK_HOME_DIR/$BACKUP_DIRNAME"
BACKUP_CONFIG="$BACKUP_DIR/config.toml"
MANIFEST="$BACKUP_DIR/manifest.txt"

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

_key_path() {
  # full dotted key path of an assignment line, quotes and whitespace removed
  # ("compaction" . pruning = ... normalizes to compaction.pruning); TOML bare
  # keys cannot contain these characters, so real key names are unaffected
  local kp
  kp=${1%%=*}
  printf '%s' "$kp" | tr -d "\"'" | tr -d '[:space:]'
}

truncate_val() {
  local v="$1"
  if [ "${#v}" -gt 58 ]; then printf '%s...' "${v:0:58}"; else printf '%s' "$v"; fi
}

_has_id() {
  # $1 = id, $2 = " id1 id2 " set
  case "$2" in
    *" $1 "*) return 0 ;;
  esac
  return 1
}

_valid_name() {
  # [model.<id>] table names must be TOML bare keys and are matched by the
  # proxy routes patterns: letters, digits, _ and - only, at most 64
  case "$1" in
    ''|__restore__) return 1 ;;
  esac
  [ "${#1}" -le 64 ] || return 1
  case "$1" in
    *[!A-Za-z0-9_-]*) return 1 ;;
  esac
  return 0
}

# ---------------------------------------------------------------- restore (menu 9)

do_restore() {
  head1 'Restore the pre-install Grok config (the backup taken at first install)'
  [ -d "$BACKUP_DIR" ] || die "Backup directory not found:
  $BACKUP_DIR
Nothing to restore - this script was probably never run, or was already restored."

  local had_config=0
  [ -f "$BACKUP_CONFIG" ] && had_config=1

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
  info "  $n. Delete backup directory $BACKUP_DIR"
  info ''

  local ans=''
  read_tty ans 'Proceed with restore? Type y to continue, anything else to cancel: '
  case "$ans" in
    y|Y|yes|YES) ;;
    *) info 'Cancelled; no files were modified.'; exit 0 ;;
  esac

  if [ "$had_config" -eq 1 ]; then
    cp "$BACKUP_CONFIG" "$CONFIG_PATH" || die 'Failed to restore config.toml'
    ok 'config.toml restored'
  else
    rm -f "$CONFIG_PATH"
    ok 'config.toml deleted (it did not exist before installation)'
  fi

  rm -rf "$BACKUP_DIR"
  ok 'backup directory cleaned up'

  info ''
  ok 'Restore complete; Grok config is back to its pre-install state.'
  info ''
  warn 'Restart Grok for this to take effect (config.toml is only read at session start)'
  exit 0
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [models] default/web_search/default_reasoning_effort and
# [endpoints] models_base_url are set, every managed [model.<id>] section is
# replaced with fresh entries, and with the cache-friendly option baked in,
# [compaction.pruning] retained = "after_request" and [features]
# title_refresh = false are set. All other content is preserved (the whole file
# is rewritten: UTF-8 without BOM, LF line endings).
do_install() {
  head1 "Configuring Grok for the proxy (default model: $MODEL_SLUG)"

  # ---- proxy address (the real upstream key lives in the proxy config; no API key needed here)

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant: the address is baked in for the current config; skip the prompt
    BASE_URL="$BAKED_BASE_URL"
  elif [ -z "$BASE_URL" ]; then
    _ask_base_url
  fi
  while [ "${BASE_URL%/}" != "$BASE_URL" ]; do BASE_URL="${BASE_URL%/}"; done
  case "$BASE_URL" in
    http://*|https://*) ;;
    *) die 'base_url must start with http:// or https://; exiting (no files were modified).' ;;
  esac
  case "$BASE_URL" in
    *'"'*) die 'base_url must not contain double quotes.' ;;
  esac

  # ---- backup (first run only; later runs keep the original pre-install backup)

  if [ ! -d "$BACKUP_DIR" ]; then
    mkdir -p "$BACKUP_DIR" || die "Cannot create backup directory: $BACKUP_DIR"
    if [ -f "$CONFIG_PATH" ]; then
      cp "$CONFIG_PATH" "$BACKUP_CONFIG" || die 'Failed to back up config.toml'
      ok "Backed up config.toml -> $BACKUP_CONFIG"
    else
      warn 'config.toml does not exist; a new one will be created'
    fi
  else
    dim "Existing backup kept: $BACKUP_DIR"
  fi
  ORIG_EXISTED=0
  [ -f "$BACKUP_CONFIG" ] && ORIG_EXISTED=1

  # ---- read the original file

  NLINES=0
  LINES=()
  if [ -f "$CONFIG_PATH" ]; then
    while IFS= read -r __l || [ -n "$__l" ]; do
      __l="${__l%$'\r'}"   # normalize CRLF configs to LF before processing
      LINES[$NLINES]="$__l"; NLINES=$((NLINES+1))
    done < "$CONFIG_PATH"
  fi

  # ---- managed id set: previous manifest + this run's entries

  MANAGED=' '
  if [ -f "$MANIFEST" ]; then
    prev=$(sed -n 's/^managed_models=//p' "$MANIFEST" 2>/dev/null | head -n 1)
    if [ -n "$prev" ]; then
      old_ifs="$IFS"; IFS=','
      for id in $prev; do
        id=$(_trim "$id")
        [ -n "$id" ] || continue
        _has_id "$id" "$MANAGED" || MANAGED="$MANAGED$id "
      done
      IFS="$old_ifs"
    fi
  fi
  for id in $CATALOG_IDS; do
    _has_id "$id" "$MANAGED" || MANAGED="$MANAGED$id "
  done
  _has_id "$SEARCH_ENTRY" "$MANAGED" || MANAGED="$MANAGED$SEARCH_ENTRY "

  OUT=()
  NOUT=0
  REPORT=()
  NREPORT=0
  out_add() { OUT[$NOUT]="$1"; NOUT=$((NOUT+1)); }
  rep_add() { REPORT[$NREPORT]="$1"; NREPORT=$((NREPORT+1)); }

  _depth=0
  _mlstate=''
  IDX=0
  IN_MODELS=0
  MODELS_FOUND=0
  SEEN_DEFAULT=0
  SEEN_SEARCH=0
  SEEN_EFFORT=0
  IN_ENDPOINTS=0
  ENDPOINTS_FOUND=0
  SEEN_MBU=0
  SEEN_HEADER=0
  SKIP_SECTION=0
  # cache-friendly: [compaction.pruning] retained = "after_request" (only when the option is baked in)
  IN_COMPACTION=0
  IN_PRUNING=0
  PRUNING_FOUND=0
  SEEN_RETAINED=0
  PRUNING_CONFLICT=''   # non-empty: the config defines compaction.pruning implicitly; appending would be invalid TOML
  PRUNING_WARN=''       # printed with the report when the cache-friendly edit had to be skipped
  # cache-friendly: [features] title_refresh = false (only when the option is baked in)
  IN_FEATURES=0
  FEATURES_FOUND=0
  SEEN_TITLE_REFRESH=0
  FEATURES_CONFLICT=''  # non-empty: the config defines features implicitly; appending would be invalid TOML
  FEATURES_WARN=''      # printed with the report when the cache-friendly edit had to be skipped

  consume_block() {
    # swallow one complete assignment (including multi-line arrays/strings) starting at IDX, advancing IDX
    while [ "$IDX" -lt "$NLINES" ]; do
      _scan_line "${LINES[$IDX]-}"
      IDX=$((IDX+1))
      if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then break; fi
    done
  }

  flush_models_keys() {
    if [ "$SEEN_DEFAULT" -eq 0 ]; then out_add "default = \"$MODEL_SLUG\""; SEEN_DEFAULT=1; fi
    if [ "$SEEN_SEARCH" -eq 0 ]; then out_add "web_search = \"$SEARCH_ENTRY\""; SEEN_SEARCH=1; fi
    if [ "$SEEN_EFFORT" -eq 0 ]; then out_add "default_reasoning_effort = \"$DEFAULT_EFFORT\""; SEEN_EFFORT=1; fi
  }

  flush_endpoints_keys() {
    if [ "$SEEN_MBU" -eq 0 ]; then out_add "models_base_url = \"$BASE_URL\""; SEEN_MBU=1; fi
  }

  while [ "$IDX" -lt "$NLINES" ]; do
    line="${LINES[$IDX]-}"
    trimmed=$(_trim "$line")

    # a leading [ is a section header only at bracket depth 0 outside multi-line strings
    is_header=0
    if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      case "$trimmed" in '['*) is_header=1 ;; esac
    fi

    if [ "$is_header" -eq 1 ]; then
      SEEN_HEADER=1
      if [ "$IN_MODELS" -eq 1 ]; then
        flush_models_keys
        IN_MODELS=0
      fi
      if [ "$IN_ENDPOINTS" -eq 1 ]; then
        flush_endpoints_keys
        IN_ENDPOINTS=0
      fi
      if [ "$IN_PRUNING" -eq 1 ]; then
        if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$SEEN_RETAINED" -eq 0 ]; then
          out_add 'retained = "after_request"'
          SEEN_RETAINED=1
          rep_add 'Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)'
        fi
        IN_PRUNING=0
      fi
      if [ "$IN_FEATURES" -eq 1 ]; then
        if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$SEEN_TITLE_REFRESH" -eq 0 ]; then
          out_add 'title_refresh = false'
          SEEN_TITLE_REFRESH=1
          rep_add 'Added title_refresh = false to existing [features] (cache-friendly)'
        fi
        IN_FEATURES=0
      fi
      IN_COMPACTION=0
      raw_hdr="$trimmed"
      raw_hdr="${raw_hdr%%]*}"
      while [ "${raw_hdr#[}" != "$raw_hdr" ]; do raw_hdr="${raw_hdr#[}"; done   # also handles [[array-table]] headers
      raw_hdr=$(_trim "$raw_hdr")
      # Whitespace is stripped too: TOML allows it around the dots in a table
      # header, so [compaction . pruning] must classify as compaction.pruning.
      hdr=$(printf '%s' "$raw_hdr" | tr -d '"'"'" | tr -d '[:space:]')
      SKIP_SECTION=0
      entry_id=''
      case "$hdr" in
        model.*) entry_id="${hdr#model.}" ;;
      esac
      # A managed id matches only when the header denotes the same TOML key this
      # script writes: the literal quoted "model.<id>", or bare model.<id> when
      # the id has no dot (a bare dotted key like [model.grok-4.6] is a nested
      # table, not the literal key, and stays as user content). The quoted form
      # also cleans up the [model."<id>"] overrides that older script versions
      # wrote for built-in takeovers, which the current version no longer emits.
      managed_hit=0
      if [ -n "$entry_id" ] && _has_id "$entry_id" "$MANAGED"; then
        case "$raw_hdr" in
          "model.\"$entry_id\"") managed_hit=1 ;;
          "model.$entry_id")
            case "$entry_id" in *.*) ;; *) managed_hit=1 ;; esac ;;
        esac
      fi
      if [ "$managed_hit" -eq 1 ]; then
        SKIP_SECTION=1
        # drop the blank separator line that preceded the replaced section, so repeated
        # runs do not pile up empty lines where managed sections used to be
        if [ "$NOUT" -gt 0 ] && [ "${OUT[$((NOUT-1))]}" = '' ]; then NOUT=$((NOUT-1)); fi
        rep_add "Replaced old [$hdr]"
      elif [ "$hdr" = 'models' ]; then
        IN_MODELS=1
        MODELS_FOUND=1
        SEEN_DEFAULT=0
        SEEN_SEARCH=0
        SEEN_EFFORT=0
      elif [ "$hdr" = 'endpoints' ]; then
        IN_ENDPOINTS=1
        ENDPOINTS_FOUND=1
        SEEN_MBU=0
      elif [ "$hdr" = 'compaction.pruning' ]; then
        IN_PRUNING=1
        PRUNING_FOUND=1
        SEEN_RETAINED=0
      elif [ "$hdr" = 'compaction' ]; then
        IN_COMPACTION=1
      elif [ "$hdr" = 'features' ]; then
        IN_FEATURES=1
        FEATURES_FOUND=1
        SEEN_TITLE_REFRESH=0
      fi
      _scan_line "$line"
      IDX=$((IDX+1))
      [ "$SKIP_SECTION" -eq 0 ] && out_add "$line"
      continue
    fi

    if [ "$SKIP_SECTION" -eq 1 ]; then
      _scan_line "$line"; IDX=$((IDX+1)); continue
    fi

    # A top-level dotted key or inline table (endpoints.models_base_url = ...,
    # models = {...}) creates the same TOML table implicitly, and a later
    # explicit [endpoints]/[models] header would make the file invalid TOML.
    # Refuse instead of appending a duplicate table. The key path comparison
    # strips quotes and spaces so "models" = {...} and models={...} are seen too.
    if [ "$SEEN_HEADER" -eq 0 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      case "$(_key_path "$trimmed")" in
        models|models.*|endpoints|endpoints.*)
          die "config.toml defines '$trimmed' before any table header, which creates the models/endpoints table implicitly; appending an explicit table would be invalid TOML. Rewrite it as an explicit [models] / [endpoints] table and re-run (no files were modified)." ;;
      esac
    fi

    # Same implicit-definition danger for the cache-friendly append: a top-level
    # 'compaction' assignment or anything under compaction.pruning (or, inside
    # [compaction], a 'pruning' assignment or anything under pruning) makes an
    # explicit [compaction.pruning] table invalid TOML. Sibling keys such as
    # compaction.keep_last_n_turns = 5 are fine: TOML allows a subtable of a
    # table created by dotted keys. Warn and skip that one edit instead of
    # refusing the whole install.
    if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$PRUNING_FOUND" -eq 0 ] && [ -z "$PRUNING_CONFLICT" ]; then
      if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
        _kp=$(_key_path "$trimmed")
        if [ "$SEEN_HEADER" -eq 0 ]; then
          case "$_kp" in
            compaction|compaction.pruning|compaction.pruning.*)
              PRUNING_CONFLICT="config.toml defines '$trimmed' before any table header, which makes an explicit [compaction.pruning] table invalid TOML" ;;
          esac
        elif [ "$IN_COMPACTION" -eq 1 ]; then
          case "$_kp" in
            pruning|pruning.*)
              PRUNING_CONFLICT="config.toml defines '$trimmed' inside [compaction], which makes an explicit [compaction.pruning] table invalid TOML" ;;
          esac
        fi
      fi
    fi

    # Same implicit-definition danger for the cache-friendly [features] append: a
    # top-level 'features' assignment or any features.* dotted key / inline table
    # creates the features table implicitly, and a later explicit [features] header
    # would make the file invalid TOML. Unlike pruning there is no sibling exception -
    # [features] itself is the table being appended, so every top-level features.*
    # definition conflicts. Warn and skip that one edit instead of refusing the
    # whole install.
    if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$FEATURES_FOUND" -eq 0 ] && [ -z "$FEATURES_CONFLICT" ]; then
      if [ "$SEEN_HEADER" -eq 0 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
        _kp=$(_key_path "$trimmed")
        case "$_kp" in
          features|features.*)
            FEATURES_CONFLICT="config.toml defines '$trimmed' before any table header, which makes an explicit [features] table invalid TOML" ;;
        esac
      fi
    fi

    # The key rewrites below apply only at scanner state zero: inside a multi-line
    # string or array a line that looks like "key = value" is content, not a key,
    # and consume_block would swallow the rest of the string/array.
    if [ "$IN_MODELS" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        default)
          oldv=$(_val_of "$trimmed")
          newv="\"$MODEL_SLUG\""
          consume_block
          out_add "default = $newv"
          SEEN_DEFAULT=1
          [ "$oldv" != "$newv" ] && rep_add "Rewrote default: $(truncate_val "$oldv") -> $newv"
          continue
          ;;
        web_search)
          oldv=$(_val_of "$trimmed")
          newv="\"$SEARCH_ENTRY\""
          consume_block
          out_add "web_search = $newv"
          SEEN_SEARCH=1
          [ "$oldv" != "$newv" ] && rep_add "Rewrote web_search: $(truncate_val "$oldv") -> $newv"
          continue
          ;;
        default_reasoning_effort)
          SEEN_EFFORT=1
          rep_add "Kept default_reasoning_effort = $(truncate_val "$(_val_of "$trimmed")")"
          ;;
      esac
    fi

    if [ "$IN_ENDPOINTS" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        models_base_url)
          oldv=$(_val_of "$trimmed")
          newv="\"$BASE_URL\""
          consume_block
          out_add "models_base_url = $newv"
          SEEN_MBU=1
          [ "$oldv" != "$newv" ] && rep_add "Rewrote endpoints.models_base_url: $(truncate_val "$oldv") -> $newv"
          continue
          ;;
      esac
    fi

    if [ "$IN_PRUNING" -eq 1 ] && [ "$CACHE_FRIENDLY" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        retained)
          oldv=$(_val_of "$trimmed")
          newv='"after_request"'
          consume_block
          out_add "retained = $newv"
          SEEN_RETAINED=1
          if [ "$oldv" != "$newv" ]; then
            rep_add "Rewrote compaction.pruning.retained: $(truncate_val "$oldv") -> $newv (cache-friendly)"
          else
            rep_add "Kept compaction.pruning.retained = $newv (cache-friendly)"
          fi
          continue
          ;;
      esac
    fi

    if [ "$IN_FEATURES" -eq 1 ] && [ "$CACHE_FRIENDLY" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        title_refresh)
          oldv=$(_val_of "$trimmed")
          newv='false'
          consume_block
          out_add "title_refresh = $newv"
          SEEN_TITLE_REFRESH=1
          if [ "$oldv" != "$newv" ]; then
            rep_add "Rewrote features.title_refresh: $(truncate_val "$oldv") -> $newv (cache-friendly)"
          else
            rep_add "Kept features.title_refresh = $newv (cache-friendly)"
          fi
          continue
          ;;
      esac
    fi

    out_add "$line"
    _scan_line "$line"
    IDX=$((IDX+1))
  done

  if [ "$IN_MODELS" -eq 1 ]; then
    flush_models_keys
  fi
  if [ "$IN_ENDPOINTS" -eq 1 ]; then
    flush_endpoints_keys
  fi
  if [ "$IN_PRUNING" -eq 1 ] && [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$SEEN_RETAINED" -eq 0 ]; then
    out_add 'retained = "after_request"'
    SEEN_RETAINED=1
    rep_add 'Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)'
  fi
  if [ "$IN_FEATURES" -eq 1 ] && [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$SEEN_TITLE_REFRESH" -eq 0 ]; then
    out_add 'title_refresh = false'
    SEEN_TITLE_REFRESH=1
    rep_add 'Added title_refresh = false to existing [features] (cache-friendly)'
  fi

  # No [endpoints] table at all: append one. models_base_url is the upgrade-proof
  # redirect - every model config inherits it, including built-in ids a future
  # Grok Build release introduces that this script has never seen, so a client
  # update cannot strand the native grok models on xAI's endpoint.
  if [ "$ENDPOINTS_FOUND" -eq 0 ]; then
    out_add ''
    out_add '[endpoints]'
    out_add "models_base_url = \"$BASE_URL\""
  fi

  # No [models] table at all: append one. (Appending, not prepending: in TOML a
  # bare key after a table header belongs to that table, so a prepended [models]
  # would swallow any pre-existing top-level keys.)
  if [ "$MODELS_FOUND" -eq 0 ]; then
    out_add ''
    out_add '[models]'
    out_add "default = \"$MODEL_SLUG\""
    out_add "web_search = \"$SEARCH_ENTRY\""
    out_add "default_reasoning_effort = \"$DEFAULT_EFFORT\""
  fi

  # Cache-friendly option (web console checkbox): [compaction.pruning] retained = "after_request"
  # stops the client replacing old tool results on every prompt, so requests below half the context
  # window keep their cached prefix. An existing table was already handled in the scan; without a
  # table, append one - unless the config defines compaction.pruning implicitly (then skip + warn).
  if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$PRUNING_FOUND" -eq 0 ]; then
    if [ -n "$PRUNING_CONFLICT" ]; then
      PRUNING_WARN="Cache-friendly edit skipped: $PRUNING_CONFLICT. Fix the config and re-run if you want it."
    else
      out_add ''
      out_add '[compaction.pruning]'
      out_add 'retained = "after_request"'
      rep_add 'Added [compaction.pruning] retained = "after_request" (cache-friendly)'
    fi
  fi

  # Cache-friendly option (web console checkbox): [features] title_refresh = false disables the
  # early-session title refresh - a request that replays the whole conversation without the tools
  # list, so its prompt never matches the main conversation's cached prefix and the history is
  # paid full price on every early turn. An existing [features] table was already handled in the
  # scan; without a table, append one - unless the config defines features implicitly (then skip + warn).
  if [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$FEATURES_FOUND" -eq 0 ]; then
    if [ -n "$FEATURES_CONFLICT" ]; then
      FEATURES_WARN="Cache-friendly edit skipped: $FEATURES_CONFLICT. Fix the config and re-run if you want it."
    else
      out_add ''
      out_add '[features]'
      out_add 'title_refresh = false'
      rep_add 'Added [features] title_refresh = false (cache-friendly)'
    fi
  fi

  # ---- append fresh managed sections

  if [ "$NOUT" -gt 0 ] && [ "${OUT[$((NOUT-1))]}" != '' ]; then out_add ''; fi
  for n in $CATALOG_IDS; do
    out_add ''
    out_add "[model.$n]"
    out_add "model = \"$n\""
    out_add "name = \"$n\""
    out_add "base_url = \"$BASE_URL\""
    out_add 'api_backend = "responses"'
    out_add "api_key = \"$BEARER_TOKEN\""
    out_add "context_window = $CONTEXT_WINDOW"
    out_add "$EFFORTS_LINE"
  done
  out_add ''
  out_add "[model.$SEARCH_ENTRY]"
  out_add "model = \"$SEARCH_WIRE\""
  out_add "name = \"$SEARCH_ENTRY\""
  out_add "base_url = \"$BASE_URL\""
  out_add 'api_backend = "responses"'
  out_add "api_key = \"$BEARER_TOKEN\""
  out_add 'supports_backend_search = true'

  # ---- atomic write (tmp first, then mv)

  TMP_CONFIG="$CONFIG_PATH.proxy429-tmp.$$"
  : > "$TMP_CONFIG" || die "Cannot write temporary file: $TMP_CONFIG"
  i=0
  while [ "$i" -lt "$NOUT" ]; do
    printf '%s\n' "${OUT[$i]}" >> "$TMP_CONFIG"
    i=$((i+1))
  done
  mv -f "$TMP_CONFIG" "$CONFIG_PATH" || die "Cannot replace $CONFIG_PATH"

  # ---- manifest for the next run's cleanup
  #
  # Written atomically (tmp + mv) like the config: under a sync-client filter
  # driver (e.g. Synology Drive), an in-place truncate + write can be seen and
  # replayed half-done, which strips the managed_models line and strands every
  # section it was supposed to clean up.

  MANAGED_LINE="managed_models=$(printf '%s' "$MANAGED" | tr ' ' ',' | sed 's/^,//; s/,$//')"
  TMP_MANIFEST="$MANIFEST.proxy429-tmp.$$"
  printf 'original_config_existed=%s\n%s\n' "$ORIG_EXISTED" "$MANAGED_LINE" > "$TMP_MANIFEST" || die "Cannot write temporary file: $TMP_MANIFEST"
  mv -f "$TMP_MANIFEST" "$MANIFEST" || die "Cannot replace $MANIFEST"
  __manifest_readback=$(sed -n 's/^managed_models=//p' "$MANIFEST" 2>/dev/null | head -n 1)
  [ "$__manifest_readback" = "${MANAGED_LINE#managed_models=}" ] || die "manifest readback mismatch at $MANIFEST (got '$__manifest_readback'); a sync client may be interfering with files in this directory. The config was written; clean up $MANIFEST manually before re-running."

  # ---- report

  info ''
  i=0
  while [ "$i" -lt "$NREPORT" ]; do dim "  - ${REPORT[$i]}"; i=$((i+1)); done
  if [ -n "$PRUNING_WARN" ]; then warn "$PRUNING_WARN"; fi
  if [ -n "$FEATURES_WARN" ]; then warn "$FEATURES_WARN"; fi
  ok "config.toml written: $CONFIG_PATH"
  dim "  default = $MODEL_SLUG, web_search = $SEARCH_ENTRY"
  dim "  model entries: $(printf '%s' "$CATALOG_IDS" | sed 's/^ //; s/ $//; s/ /, /g')  (+ $SEARCH_ENTRY)"
  dim "  base_url = $BASE_URL, context_window = $CONTEXT_WINDOW"
  dim "  [endpoints] models_base_url = $BASE_URL (all built-in and future model ids inherit it, so client upgrades stay on the proxy)"
  if [ "$CACHE_FRIENDLY" -eq 1 ] && { [ "$PRUNING_FOUND" -eq 1 ] || [ -z "$PRUNING_CONFLICT" ]; }; then
    dim '  [compaction.pruning] retained = "after_request" (cache-friendly: prompts below half the context window keep their cached prefix)'
  fi
  if [ "$CACHE_FRIENDLY" -eq 1 ] && { [ "$FEATURES_FOUND" -eq 1 ] || [ -z "$FEATURES_CONFLICT" ]; }; then
    dim '  [features] title_refresh = false (cache-friendly: no early-session title refresh - its tool-less history request always pays full price)'
  fi
  info ''
  ok 'Configuration complete.'
  if [ -z "${XAI_API_KEY:-}" ]; then
    info ''
    warn 'XAI_API_KEY is not set in this shell. Grok authenticates the startup model-list fetch with it; without it the fetch fails (sectioned models still work). Any non-empty value is fine - the proxy does not verify it:'
    dim '  export XAI_API_KEY=proxy429'
    dim '  (add that line to your shell profile so every session sees it)'
  fi
  info ''
  warn 'Restart Grok / start a new session for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- menu + entry

CATALOG_IDS=' '   # " id1 id2 " (validated names only, spaces are separators)
SEARCH_ENTRY=''
SEARCH_WIRE=''

_add_catalog() {
  _has_id "$1" "$CATALOG_IDS" && return 0
  CATALOG_IDS="$CATALOG_IDS$1 "
}

main() {
  head1 "Grok Build <-> Proxy429 one-click setup  v$SCRIPT_VERSION"
  dim "Grok config directory: $GROK_HOME_DIR"

  # The .grok directory is the only hard prerequisite (every file we touch lives in it)
  [ -d "$GROK_HOME_DIR" ] || die "Grok config directory not found:
  $GROK_HOME_DIR
Please install and run Grok Build once (the first run creates this directory), or set
the GROK_HOME environment variable and retry."

  if [ "$BAKED_MODEL" = '__restore__' ]; then
    # web-console variant (restore): skip the menu and go straight to restore
    do_restore
  fi

  if [ -n "$BAKED_MODEL" ]; then
    # web-console variant: the model was chosen on the page and baked in; skip the menu
    MODEL_SLUG="$BAKED_MODEL"
    if [ -n "$BAKED_CATALOG" ]; then
      old_ifs="$IFS"; IFS=','
      for n in $BAKED_CATALOG; do _add_catalog "$(_trim "$n")"; done
      IFS="$old_ifs"
    else
      _add_catalog "$MODEL_SLUG"
    fi
    if [ -n "$BAKED_SEARCH" ]; then
      case "$BAKED_SEARCH" in
        *:*)
          SEARCH_ENTRY="${BAKED_SEARCH%%:*}"
          SEARCH_WIRE="${BAKED_SEARCH#*:}"
          ;;
        *) die "BAKED_SEARCH must be <entry>:<wire-model>; got '$BAKED_SEARCH'." ;;
      esac
    fi
    ok "Target model (set by the web-console variant): $MODEL_SLUG"
  else
    info ''
    info 'Choose an action:'
    info "  1. Use $DEFAULT_MODEL (matches the $DEFAULT_MODEL* route group in the shipped config template)"
    info '  3. Custom model name (matched against the proxy routes patterns)'
    info '  9. Restore the pre-install backup (discards edits made after installation)'
    info ''

    CHOICE=''
    ATTEMPT=0
    while :; do
      read_tty CHOICE 'Enter 1 / 3 / 9: '
      case "$CHOICE" in
        1|3|9) break ;;
      esac
      ATTEMPT=$((ATTEMPT+1))
      [ "$ATTEMPT" -ge 3 ] && die 'Invalid choice; exiting (no files were modified).'
      warn 'Invalid input; please enter 1, 3 or 9.'
    done

    case "$CHOICE" in
      1) MODEL_SLUG="$DEFAULT_MODEL" ;;
      3) read_tty MODEL_SLUG 'Enter a model name (matched against the proxy routes patterns): ' ;;
      9) do_restore ;;
    esac
    MODEL_SLUG=$(_trim "$MODEL_SLUG")
    _add_catalog "$MODEL_SLUG"

    _ask_base_url
  fi

  _valid_name "$MODEL_SLUG" || die "Invalid model name '$MODEL_SLUG' (allowed: letters, digits, _ and -, at most 64)."
  for n in $CATALOG_IDS; do
    _valid_name "$n" || die "Invalid catalog entry '$n' (allowed: letters, digits, _ and -, at most 64; __restore__ reserved)."
  done
  _has_id "$MODEL_SLUG" "$CATALOG_IDS" || _add_catalog "$MODEL_SLUG"

  [ -n "$SEARCH_ENTRY" ] || SEARCH_ENTRY="$MODEL_SLUG-search"
  # The search entry id must not shadow a catalog entry (the same table name
  # would merge)
  while _has_id "$SEARCH_ENTRY" "$CATALOG_IDS"; do SEARCH_ENTRY="$SEARCH_ENTRY-search"; done
  [ -n "$SEARCH_WIRE" ] || SEARCH_WIRE="$MODEL_SLUG-search"

  do_install
}

main
exit 0
}
