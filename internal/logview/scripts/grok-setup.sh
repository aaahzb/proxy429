#!/usr/bin/env bash
# Grok Build <-> Proxy429 one-click setup (macOS / Linux)
#
# Usage:
#   bash ./grok-setup.sh
#   (usually without saving to disk: the web console Grok section gives you
#     bash <(curl -fsSL <proxy-address>/__groksetup.sh?...)
#   with the address baked in for the current config - the install runs
#   without prompts; the restore variant asks for confirmation)
#
# Menu (interactive variant without baked parameters):
#   1 = configure Grok Build for this proxy (asks for the address)
#   9 = restore the pre-install backup (discards edits made after installation)
#
# Same logic as grok-setup.ps1 (Windows): backup/restore + surgical config.toml
# rewrite (section-aware line scanner) + atomic write. The proxy does not
# verify the client token (each route's api field injects the real upstream
# key), so no key prompt exists here.
#
# The script writes addresses only - it never writes a model name:
#
#   [endpoints] xai_api_base_url      public-API base: both the chat lane and Grok's
#                                     built-in web-search sub-client follow it, so
#                                     every model config (built-in ids like
#                                     grok-4.6 and ids a future Grok Build release
#                                     adds) stays on the proxy with no re-run
#   [features]  remote_fetch = false  disable the startup model-list fetch: the
#                                     client keeps its own built-in catalog (the
#                                     /model picker shows Grok's native ids, which
#                                     grow with client upgrades), and the proxy
#                                     routes those native names via the routes
#                                     patterns
#
# Any [endpoints] models_base_url (including one left behind by earlier versions
# of this script, or one written by hand) is removed: its mere presence makes
# Grok skip its built-in model catalog (field test with Grok Build 1.0.100 - with
# the key the picker lists no models at all; without it the picker shows
# grok-4.6 (default) + grok-4.5 while the chat lane still follows
# xai_api_base_url).
#
# Model entries written by earlier versions of this script ([model.<id>] sections,
# [models] default/web_search) are removed on the first run of this version; a
# default/web_search value the pre-install backup also had is restored instead.
# [models] default_reasoning_effort is left untouched (an effort level, not a
# model name; Grok keeps sending/displaying effort with it).
#
# With the web console's "cache-friendly" option baked in (BAKED_CACHE_FRIENDLY=1),
# the script also rewrites [compaction.pruning] retained = "after_request" in
# place when the table exists and appends the table otherwise. That setting stops
# requests below half the context window from replacing old tool results, so
# their cached prompt prefix survives across turns. Without the option the table
# is left untouched. A config that already defines compaction.pruning implicitly
# (a top-level dotted key naming the table itself, or an inline table) cannot
# take an explicit table header; the script warns and skips that one edit instead
# of writing invalid TOML.

set -uo pipefail

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='2.0.0'
DEFAULT_BASE_URL='http://127.0.0.1:8081/v1'
BACKUP_DIRNAME='backup-proxy429'
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it

# The command shown on the web console fetches a baked variant from this proxy:
# these empty strings get replaced with real values (replacement anchors, do not
# change the format). A non-empty base skips the menu, so paste-and-run works.
# BAKED_MODEL only ever carries the __restore__ sentinel: the handler drops every
# other model value (old console URLs may still carry one) and the script writes
# no model names.
BAKED_BASE_URL=''
BAKED_MODEL=''
BAKED_CACHE_FRIENDLY=''

BASE_URL=''     # asked at install time or baked in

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

# String content of a TOML value for membership checks: "x" / 'x' returns x
# even with a comment after the closing quote; anything else is returned
# trimmed as-is.
_string_val() {
  local v
  v=$(_trim "$1")
  case "$v" in
    '"'*)
      v="${v#\"}"
      case "$v" in *'"'*) v="${v%%\"*}" ;; esac
      ;;
    "'"*)
      v="${v#\'}"
      case "$v" in *"'"*) v="${v%%\'*}" ;; esac
      ;;
  esac
  printf '%s' "$v"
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

  # The Windows script persists a placeholder XAI_API_KEY at User scope and
  # records it with a marker inside the backup directory; the backup directory
  # goes away here, and the environment variable is left to the user.
  rm -rf "$BACKUP_DIR"
  ok 'backup directory cleaned up'

  info ''
  ok 'Restore complete; Grok config is back to its pre-install state.'
  info ''
  warn 'Restart Grok for this to take effect (config.toml is only read at session start)'
  exit 0
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [endpoints] xai_api_base_url points at the proxy, any
# [endpoints] models_base_url (including one written by earlier versions of this
# script) is removed (its presence would empty Grok's built-in model catalog),
# [features] remote_fetch is set to false, model entries and [models] default/web_search left behind by
# earlier versions of this script are removed (values the pre-install backup had
# are restored), and with the cache-friendly option baked in [compaction.pruning]
# retained = "after_request" is set. All other content is preserved (the whole
# file is rewritten: UTF-8 without BOM, LF line endings).
do_install() {
  head1 'Configuring Grok for the proxy (addresses only; the model picker keeps Grok'\''s native catalog)'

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
    *\\*) die 'base_url must not contain backslashes.' ;;
  esac

  # ---- backup (first run only; later runs keep the original pre-install backup)

  if [ ! -d "$BACKUP_DIR" ]; then
    mkdir -p "$BACKUP_DIR" || die "Cannot create backup directory: $BACKUP_DIR"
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
      warn 'config.toml does not exist; a new one will be created'
    fi
  else
    dim "Existing backup kept: $BACKUP_DIR"
  fi
  ORIG_EXISTED=0
  [ -f "$BACKUP_CONFIG" ] && ORIG_EXISTED=1

  # ---- [models] default/web_search values of the pre-install backup: when this
  # script's earlier version overwrote them with a managed model id, the original
  # values come back instead of the keys simply disappearing. A value that spans
  # multiple lines (a multi-line string or array) is not captured: the restore
  # writer handles one-line values only, and writing back a truncated fragment
  # would corrupt the config, so such a key is treated as if the backup had none.

  BACKUP_MODELS_DEFAULT=''
  BACKUP_MODELS_SEARCH=''
  BACKUP_HAS_DEFAULT=0
  BACKUP_HAS_SEARCH=0
  if [ -f "$BACKUP_CONFIG" ]; then
    _depth=0
    _mlstate=''
    _b_in_models=0
    while IFS= read -r __l || [ -n "$__l" ]; do
      __l="${__l%$'\r'}"
      __t=$(_trim "$__l")
      _b_is_header=0
      if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
        case "$__t" in '['*) _b_is_header=1 ;; esac
      fi
      if [ "$_b_is_header" -eq 1 ]; then
        __rh="$__t"; __rh="${__rh%%]*}"
        while [ "${__rh#[}" != "$__rh" ]; do __rh="${__rh#[}"; done
        __rh=$(_trim "$__rh")
        __h=$(printf '%s' "$__rh" | tr -d '"'"'" | tr -d '[:space:]')
        case "$__h" in
          models) _b_in_models=1 ;;
          *) _b_in_models=0 ;;
        esac
        _scan_line "$__l"
        continue
      fi
      __cap=''
      if [ "$_b_in_models" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
        __k=$(_key_of "$__l")
        case "$__k" in
          default)
            [ "$BACKUP_HAS_DEFAULT" -eq 0 ] && { BACKUP_MODELS_DEFAULT=$(_val_of "$__t"); BACKUP_HAS_DEFAULT=1; __cap=default; }
            ;;
          web_search)
            [ "$BACKUP_HAS_SEARCH" -eq 0 ] && { BACKUP_MODELS_SEARCH=$(_val_of "$__t"); BACKUP_HAS_SEARCH=1; __cap=web_search; }
            ;;
        esac
      fi
      _scan_line "$__l"
      # The capture line opened a multi-line string/array: the one-line value would be a
      # dangling fragment, so drop it (the restore path then removes the managed value).
      if [ -n "$__cap" ] && { [ -n "$_mlstate" ] || [ "$_depth" -ne 0 ]; }; then
        case "$__cap" in
          default) BACKUP_MODELS_DEFAULT=''; BACKUP_HAS_DEFAULT=0 ;;
          web_search) BACKUP_MODELS_SEARCH=''; BACKUP_HAS_SEARCH=0 ;;
        esac
      fi
    done < "$BACKUP_CONFIG"
  fi

  # ---- read the original file

  NLINES=0
  LINES=()
  if [ -f "$CONFIG_PATH" ]; then
    while IFS= read -r __l || [ -n "$__l" ]; do
      __l="${__l%$'\r'}"   # normalize CRLF configs to LF before processing
      LINES[$NLINES]="$__l"; NLINES=$((NLINES+1))
    done < "$CONFIG_PATH"
  fi

  # ---- managed id set from the previous manifest. This version writes no model
  # entries; the ids recorded by an earlier run are used once to remove what it
  # wrote ([model.<id>] sections and [models] default/web_search values), and an
  # interrupted earlier run leaves them in place for the re-run.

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
  IN_ENDPOINTS=0
  ENDPOINTS_FOUND=0
  SEEN_XABU=0
  IN_FEATURES=0
  FEATURES_FOUND=0
  SEEN_RF=0
  SEEN_HEADER=0
  SKIP_SECTION=0
  # cache-friendly: [compaction.pruning] retained = "after_request" (only when the option is baked in)
  IN_COMPACTION=0
  IN_PRUNING=0
  PRUNING_FOUND=0
  SEEN_RETAINED=0
  PRUNING_CONFLICT=''   # non-empty: the config defines compaction.pruning implicitly; appending would be invalid TOML
  PRUNING_WARN=''       # printed with the report when the cache-friendly edit had to be skipped

  consume_block() {
    # swallow one complete assignment (including multi-line arrays/strings) starting at IDX, advancing IDX
    while [ "$IDX" -lt "$NLINES" ]; do
      _scan_line "${LINES[$IDX]-}"
      IDX=$((IDX+1))
      if [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then break; fi
    done
  }

  flush_section_keys() {
    if [ "$IN_ENDPOINTS" -eq 1 ]; then
      if [ "$SEEN_XABU" -eq 0 ]; then out_add "xai_api_base_url = \"$BASE_URL\""; SEEN_XABU=1; rep_add 'Added endpoints.xai_api_base_url'; fi
    fi
    if [ "$IN_FEATURES" -eq 1 ]; then
      if [ "$SEEN_RF" -eq 0 ]; then out_add 'remote_fetch = false'; SEEN_RF=1; rep_add 'Added features.remote_fetch = false (no startup model-list fetch)'; fi
    fi
    if [ "$IN_PRUNING" -eq 1 ] && [ "$CACHE_FRIENDLY" -eq 1 ] && [ "$SEEN_RETAINED" -eq 0 ]; then
      out_add 'retained = "after_request"'
      SEEN_RETAINED=1
      rep_add 'Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)'
    fi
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
      flush_section_keys
      IN_MODELS=0
      IN_ENDPOINTS=0
      IN_FEATURES=0
      IN_COMPACTION=0
      IN_PRUNING=0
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
      # script wrote: the literal quoted "model.<id>", or bare model.<id> when
      # the id has no dot (a bare dotted key like [model.grok-4.6] is a nested
      # table, not the literal key, and stays as user content). The quoted form
      # also cleans up the [model."<id>"] overrides that older script versions
      # wrote for built-in takeovers.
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
        # drop the blank separator line that preceded the removed section, so repeated
        # runs do not pile up empty lines where managed sections used to be
        if [ "$NOUT" -gt 0 ] && [ "${OUT[$((NOUT-1))]}" = '' ]; then NOUT=$((NOUT-1)); fi
        rep_add "Removed old [$hdr] (written by an earlier proxy429 setup)"
      elif [ "$hdr" = 'models' ]; then
        IN_MODELS=1
        MODELS_FOUND=1
      elif [ "$hdr" = 'endpoints' ]; then
        IN_ENDPOINTS=1
        ENDPOINTS_FOUND=1
        SEEN_XABU=0
      elif [ "$hdr" = 'features' ]; then
        IN_FEATURES=1
        FEATURES_FOUND=1
        SEEN_RF=0
      elif [ "$hdr" = 'compaction.pruning' ]; then
        IN_PRUNING=1
        PRUNING_FOUND=1
        SEEN_RETAINED=0
      elif [ "$hdr" = 'compaction' ]; then
        IN_COMPACTION=1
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
    # models = {...}, features = {...}) creates the same TOML table implicitly,
    # and a later explicit header would make the file invalid TOML. Refuse
    # instead of appending a duplicate table. The key path comparison strips
    # quotes and spaces so "models" = {...} and models={...} are seen too.
    if [ "$SEEN_HEADER" -eq 0 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      case "$(_key_path "$trimmed")" in
        models|models.*|endpoints|endpoints.*|features|features.*)
          die "config.toml defines '$trimmed' before any table header, which creates the models/endpoints/features table implicitly; appending an explicit table would be invalid TOML. Rewrite it as an explicit table and re-run (no files were modified)." ;;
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

    # The key rewrites below apply only at scanner state zero: inside a multi-line
    # string or array a line that looks like "key = value" is content, not a key,
    # and consume_block would swallow the rest of the string/array.
    if [ "$IN_MODELS" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        default|web_search)
          oldv=$(_val_of "$trimmed")
          # Only values this script's earlier versions wrote (one representative
          # name per routes pattern, recorded in the manifest) are touched; a
          # user's own setting stays byte for byte.
          if _has_id "$(_string_val "$oldv")" "$MANAGED"; then
            consume_block
            if [ "$k" = default ]; then
              if [ "$BACKUP_HAS_DEFAULT" -eq 1 ]; then
                out_add "default = $BACKUP_MODELS_DEFAULT"
                rep_add "Restored models.default from the pre-install backup: $(truncate_val "$BACKUP_MODELS_DEFAULT")"
              else
                rep_add "Removed models.default = $(truncate_val "$oldv") (written by an earlier proxy429 setup)"
              fi
            else
              if [ "$BACKUP_HAS_SEARCH" -eq 1 ]; then
                out_add "web_search = $BACKUP_MODELS_SEARCH"
                rep_add "Restored models.web_search from the pre-install backup: $(truncate_val "$BACKUP_MODELS_SEARCH")"
              else
                rep_add "Removed models.web_search = $(truncate_val "$oldv") (written by an earlier proxy429 setup)"
              fi
            fi
            continue
          fi
          ;;
      esac
    fi

    if [ "$IN_ENDPOINTS" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        models_base_url)
          # The key's mere presence suppresses Grok's built-in model catalog, whoever wrote
          # it (earlier versions of this script included), so it must go for the picker to show native ids.
          oldv=$(_val_of "$trimmed")
          consume_block
          rep_add "Removed endpoints.models_base_url: $(truncate_val "$oldv") (Grok keeps its built-in model catalog; chat and search follow xai_api_base_url)"
          continue
          ;;
        xai_api_base_url)
          oldv=$(_val_of "$trimmed")
          newv="\"$BASE_URL\""
          consume_block
          out_add "$k = $newv"
          SEEN_XABU=1
          [ "$oldv" != "$newv" ] && rep_add "Rewrote endpoints.$k: $(truncate_val "$oldv") -> $newv"
          continue
          ;;
      esac
    fi

    if [ "$IN_FEATURES" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        remote_fetch)
          oldv=$(_val_of "$trimmed")
          consume_block
          out_add 'remote_fetch = false'
          SEEN_RF=1
          [ "$oldv" != 'false' ] && rep_add "Rewrote features.remote_fetch: $(truncate_val "$oldv") -> false (client keeps its built-in model catalog)"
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

    out_add "$line"
    _scan_line "$line"
    IDX=$((IDX+1))
  done

  flush_section_keys

  # No [endpoints] table at all: append one. xai_api_base_url alone redirects both the
  # chat lane and the built-in web-search sub-client (measured with Grok Build 1.0.100:
  # every native model config follows it). models_base_url is deliberately not written:
  # its mere presence makes the client skip its built-in model catalog, so the picker
  # would come up empty - there is no model list on the proxy to replace it with.
  if [ "$ENDPOINTS_FOUND" -eq 0 ]; then
    out_add ''
    out_add '[endpoints]'
    out_add "xai_api_base_url = \"$BASE_URL\""
  fi

  # No [features] table at all: append one with remote_fetch off. With the fetch
  # off the client never requests a model list and keeps its own built-in
  # catalog, so the picker shows native grok ids that grow with client
  # upgrades and the proxy routes them via the routes patterns.
  if [ "$FEATURES_FOUND" -eq 0 ]; then
    out_add ''
    out_add '[features]'
    out_add 'remote_fetch = false'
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

  # ---- atomic write (tmp first, then mv)

  TMP_CONFIG="$CONFIG_PATH.proxy429-tmp.$$"
  : > "$TMP_CONFIG" || die "Cannot write temporary file: $TMP_CONFIG"
  i=0
  while [ "$i" -lt "$NOUT" ]; do
    printf '%s\n' "${OUT[$i]}" >> "$TMP_CONFIG"
    i=$((i+1))
  done
  mv -f "$TMP_CONFIG" "$CONFIG_PATH" || die "Cannot replace $CONFIG_PATH"

  # ---- manifest for the next run's cleanup.
  #
  # The managed id set is emptied on purpose: this version writes no model
  # entries, and a stale id set would delete a [model.<id>] section the user
  # creates afterwards by hand. Written atomically (tmp + mv) like the config:
  # under a sync-client filter driver (e.g. Synology Drive), an in-place
  # truncate + write can be seen and replayed half-done, which strips the
  # managed_models line and strands every section it was supposed to clean up.

  MANAGED_LINE='managed_models='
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
  ok "config.toml written: $CONFIG_PATH"
  dim "  base_url = $BASE_URL"
  dim '  [endpoints] xai_api_base_url -> the proxy (chat lane and built-in web search; Grok keeps its built-in model catalog)'
  dim '  [features] remote_fetch = false (Grok keeps its own model catalog; the /model picker shows native grok ids)'
  if [ "$CACHE_FRIENDLY" -eq 1 ] && { [ "$PRUNING_FOUND" -eq 1 ] || [ -z "$PRUNING_CONFLICT" ]; }; then
    dim '  [compaction.pruning] retained = "after_request" (cache-friendly: prompts below half the context window keep their cached prefix)'
  fi
  info ''
  ok 'Configuration complete.'
  if [ -z "${XAI_API_KEY:-}" ]; then
    info ''
    warn 'XAI_API_KEY is not set in this shell. Grok attaches it to its requests, and the proxy accepts any value (it does not verify it):'
    dim '  export XAI_API_KEY=proxy429'
    dim '  (add that line to your shell profile so every session sees it)'
  fi
  info ''
  warn 'Restart Grok / start a new session for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- menu + entry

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

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant (install/update): the address is baked in, run without prompts
    # (old console URLs may also carry model/catalog/search/ctx parameters; they are
    # ignored - this version writes no model names)
    ok 'Installing from the web-console command (the address is baked in)'
    do_install
    exit 0
  fi

  info ''
  info 'Choose an action:'
  info '  1. Configure Grok Build for this proxy (writes addresses only; model names stay native)'
  info '  9. Restore the pre-install backup (discards edits made after installation)'
  info ''

  CHOICE=''
  ATTEMPT=0
  while :; do
    read_tty CHOICE 'Enter 1 / 9: '
    case "$CHOICE" in
      1|9) break ;;
    esac
    ATTEMPT=$((ATTEMPT+1))
    [ "$ATTEMPT" -ge 3 ] && die 'Invalid choice; exiting (no files were modified).'
    warn 'Invalid input; please enter 1 or 9.'
  done

  case "$CHOICE" in
    1) _ask_base_url ;;
    9) do_restore ;;
  esac

  do_install
}

main
exit 0
}
