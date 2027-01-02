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
#   1 = write the proxy config (asks for the address)
#   2 = restore the pre-install backup (discards edits made after installation)
#
# Same logic as grok-setup.ps1 (Windows): backup/restore + surgical config.toml
# rewrite (section-aware line scanner) + atomic write. The proxy does not
# verify the client token (each route's api field injects the real upstream
# key), so no key prompt exists here.
#
# The install writes addresses and context-window settings, never a default
# model name:
#
#   [endpoints] xai_api_base_url      public-API base: both the chat lane and Grok's
#                                     built-in web-search sub-client follow it, so
#                                     every model config (built-in ids like
#                                     <model-id> and ids a future Grok Build release
#                                     adds) stays on the proxy with no re-run
#   [features]  remote_fetch = false  disable the startup model-list fetch: the
#                                     client keeps its own built-in catalog (the
#                                     /model picker shows Grok's native ids, which
#                                     grow with client upgrades), and the proxy
#                                     routes those native names via the routes
#                                     patterns
#   [session]   auto_compact_threshold_percent
#                                     compact at this percentage of a model's
#                                     context window (default 95)
#   [model."<id>"] context_window     the window size declared for every model id
#                                     `grok models` currently lists (default
#                                     500000). Grok only compacts inside the
#                                     window it believes a model has; the ids are
#                                     read from a throwaway GROK_HOME so the call
#                                     stays offline. Re-run this install after
#                                     upgrading Grok so new built-in models also
#                                     get the window. When the enumeration fails
#                                     the script warns and skips only these
#                                     per-model writes.
#
# When XAI_API_KEY is unset (not in this shell and not in the usual startup
# files), the install also writes a marked block exporting the placeholder key
# into the user's shell rc file (~/.zshrc for zsh, ~/.bash_profile on macOS /
# ~/.bashrc on Linux for bash, ~/.profile otherwise):
#
#   # >>> proxy429 grok build setup >>>
#   export XAI_API_KEY='proxy429'
#   # <<< proxy429 grok build setup <<<
#
# Grok attaches the key to its requests (the proxy does not verify it) and
# skips its grok.com browser sign-in; without any key it opens the sign-in on
# first launch. The block takes effect in new terminals (the invoking terminal
# needs `source <rc>` or a restart). The backup directory records the rc file
# in xai-api-key-created; restore removes the block again, but only while it
# still carries the placeholder line - a block the user edited stays.
#
# Auto-review prompt type ([auto_mode] prompt_type, independent of cache-friendly):
# On every install - with cache-friendly on, off, or unset - the script writes
# [auto_mode] prompt_type = "bare_instructions" into config.toml (an existing
# prompt_type key is rewritten in place; an existing [auto_mode] table without
# it gains the key; sibling keys such as enabled are left untouched). Grok's
# default review prompt (full) appends the whole recent conversation and past
# permission decisions to every permission-check request, which can grow to
# hundreds of thousands of tokens and trip Grok's local context-window check;
# bare_instructions sends only Grok's review rules (plus any custom review
# prompt) and the proposed action, so review requests stay small. AGENTS.md
# project instructions and past decisions are not sent in this mode either, so
# a destructive command justified only by an earlier user message is more
# likely to ask you instead of being auto-allowed (a review failure also falls
# back to asking). Because prompt_type lives in config.toml, restore undoes it
# together with the config.toml backup restore. Earlier 2.3.0 script versions
# wrote a marked rc block exporting GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE
# instead; Grok's launcher overrides that variable from config.toml, so this
# version no longer writes that block on install. Restore still removes a
# pristine legacy rc block when an older version's auto-review-prompt-type
# marker is present. Fully quit Grok and its background service, then start
# Grok again for this to take effect (prompt_type applies when Grok's
# background review service starts).
#
# Any [endpoints] models_base_url (including one left behind by earlier versions
# of this script, or one written by hand) is removed: its mere presence makes
# Grok skip its built-in model catalog (field test with Grok Build 1.0.100 - with
# the key the picker lists no models at all; without it the picker shows
# <model-id> (default) + <model-id-b> while the chat lane still follows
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
# their cached prompt prefix survives across turns. Baking 0 (the console's box
# unchecked) does the reverse: the retained this script writes is removed, and
# the table is dropped when nothing else is left in it - a retained value of the
# user's own, other keys and comments keep the table. With no baked value at all
# (a link from an older console) the table is left untouched. A config that
# already defines compaction.pruning implicitly (a top-level dotted key naming
# the table itself, or an inline table) cannot take an explicit table header; the
# script warns and skips that one edit instead of writing invalid TOML.

set -uo pipefail

# ============================================================================
# FORBIDDEN - HARD USER RULE / 硬性规则
# 严禁把模型名字显式写到编程工具的配置里
# NEVER write any model name explicitly into a coding tool's configuration.
# The coding tool must keep its OWN built-in model names. This script may only
# configure connectivity (base_url / context window). No model name literal
# lives in this script, no default model is chosen, no model is renamed or
# pinned.
# Grok exception, and the only one: [model."<id>"] tables keyed by the model
# ids the installed Grok itself lists are written ONLY to attach a context
# window. The ids are read from the client at install time; the client's own
# catalog stays authoritative.
# ============================================================================

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='2.4.0'
DEFAULT_BASE_URL='http://127.0.0.1:8081/v1'
DEFAULT_CTX='500000'
DEFAULT_COMPACT='95'
BACKUP_DIRNAME='backup-proxy429'
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it
AUTO_PROMPT_TYPE='bare_instructions'

# The command shown on the web console fetches a baked variant from this proxy:
# these empty strings get replaced with real values (replacement anchors, do not
# change the format). A non-empty base or action skips the menu, so paste-and-run
# works. The console sends the same shared context-window / compact-threshold
# values to every client script; standalone runs fall back to Grok's larger
# default window (500000) and 95%.
BAKED_BASE_URL=''
BAKED_CONTEXT_WINDOW=''
BAKED_COMPACT_PERCENT=''
BAKED_CACHE_FRIENDLY=''
BAKED_ACTION=''

BASE_URL=''         # asked at install time or baked in
CTX_WINDOW=''       # resolved from BAKED_CONTEXT_WINDOW or DEFAULT_CTX
COMPACT_PERCENT=''  # resolved from BAKED_COMPACT_PERCENT or DEFAULT_COMPACT
MODEL_IDS=' '       # " id1 id2 " set of enumerated built-in model ids
MODEL_COUNT=0

CACHE_FRIENDLY=0
[ "$BAKED_CACHE_FRIENDLY" = '1' ] && CACHE_FRIENDLY=1
# cache=0 (the console's checkbox was unchecked): remove the retained this script writes, and drop
# the table when nothing else is left in it. An empty anchor (a link baked by an older console) still
# leaves the whole table untouched.
CACHE_OFF=0
[ "$BAKED_CACHE_FRIENDLY" = '0' ] && CACHE_OFF=1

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
  BASE_URL=$(_trim "$BASE_URL")
  [ -z "$BASE_URL" ] && BASE_URL="$DEFAULT_BASE_URL"
  return 0
}

# ---------------------------------------------------------------- paths

GROK_HOME_DIR="${GROK_HOME:-$HOME/.grok}"
CONFIG_PATH="$GROK_HOME_DIR/config.toml"
BACKUP_DIR="$GROK_HOME_DIR/$BACKUP_DIRNAME"
BACKUP_CONFIG="$BACKUP_DIR/config.toml"
MANIFEST="$BACKUP_DIR/manifest.txt"

# ---------------------------------------------------------------- shell rc block (XAI_API_KEY placeholder)

KEY_BLOCK_OPEN='# >>> proxy429 grok build setup >>>'
KEY_BLOCK_CLOSE='# <<< proxy429 grok build setup <<<'
KEY_EXPORT_LINE="export XAI_API_KEY='$BEARER_TOKEN'"
KEY_MARKER="$BACKUP_DIR/xai-api-key-created"

# Shell startup file the current shell reads (same rule as claude-setup.sh).
_rc_file() {
  case "${SHELL:-}" in
    zsh|*/zsh) printf '%s' "${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash|*/bash)
      # macOS Terminal runs login shells, which read .bash_profile, not .bashrc.
      if [ "$(uname -s 2>/dev/null)" = Darwin ]; then
        printf '%s' "$HOME/.bash_profile"
      else
        printf '%s' "$HOME/.bashrc"
      fi ;;
    *) printf '%s' "$HOME/.profile" ;;
  esac
}

# Resolve a symlinked rc file (dotfiles managers keep ~/.zshrc as a link) so
# the atomic rename replaces the target file, not the link.
_resolve_path() {
  local p="$1" n=0 t=''
  while [ -L "$p" ] && [ "$n" -lt 16 ]; do
    t=$(readlink "$p" 2>/dev/null) || break
    case "$t" in
      /*) p="$t" ;;
      *)  p="$(dirname "$p")/$t" ;;
    esac
    n=$((n + 1))
  done
  printf '%s' "$p"
}

_has_key_block() {
  [ -f "$1" ] && grep -qF "$KEY_BLOCK_OPEN" "$1"
}

# True when the file defines a non-empty XAI_API_KEY outside the marked block
# (a commented-out or empty assignment does not count).
_key_def_outside_block() {
  [ -f "$1" ] || return 1
  _strip_key_block "$1" 2>/dev/null \
    | grep -Eq '^[[:space:]]*(export[[:space:]]+)?XAI_API_KEY[[:space:]]*=[[:space:]]*[^[:space:]]'
}

# True when the file holds our block and the block still carries exactly the
# placeholder line (an edited block is left alone by rewrite and restore).
_key_block_pristine() {
  [ -f "$1" ] || return 1
  awk -v bo="$KEY_BLOCK_OPEN" -v bc="$KEY_BLOCK_CLOSE" -v want="$KEY_EXPORT_LINE" '
    $0 == bo { skip = 1; lines = 0; ok = 1; next }
    $0 == bc { if (skip) { skip = 0; if (ok && lines == 1) found = 1 } ; next }
    skip     { lines++; if ($0 != want) ok = 0; next }
    END      { exit(found ? 0 : 1) }
  ' "$1"
}

# Prints $1 without the marked block. A truncated file (opening marker with no
# closing one) must not swallow the rest of the file: the buffered content is
# printed at EOF with only the unmatched marker dropped.
_strip_key_block() {
  awk -v bo="$KEY_BLOCK_OPEN" -v bc="$KEY_BLOCK_CLOSE" '
    $0 == bo { skip = 1; buf = ""; next }
    $0 == bc { if (skip) { skip = 0; buf = ""; next } }
    skip     { buf = buf $0 "\n"; next }
             { print }
    END      { if (skip && buf != "") printf "%s", buf }
  ' "$1"
}

# Rewrites the rc file: strips any previous block, appends a fresh one (tmp +
# rename; a symlinked rc is replaced through to its target). Returns non-zero
# when the rc file could not be written or the read-back sees no single block.
_write_key_block() {
  local rc="$1" rw tmp
  rw=$(_resolve_path "$rc")
  tmp="$rw.proxy429-tmp.$$"
  if [ -f "$rc" ]; then
    _strip_key_block "$rc" > "$tmp" 2>/dev/null || { rm -f "$tmp"; return 1; }
  else
    : > "$tmp" || return 1
  fi
  {
    printf '%s\n' "$KEY_BLOCK_OPEN"
    printf '%s\n' "$KEY_EXPORT_LINE"
    printf '%s\n' "$KEY_BLOCK_CLOSE"
  } >> "$tmp" || { rm -f "$tmp"; return 1; }
  mv -f "$tmp" "$rw" || { rm -f "$tmp"; return 1; }
  [ "$(grep -cF "$KEY_BLOCK_OPEN" "$rc" 2>/dev/null)" = '1' ]
}

# Writes the placeholder block when no key is set anywhere we can see. A value
# in the environment or in a startup file is never overridden; an edited block
# is left alone. The rc path goes into the backup directory for restore.
persist_api_key() {
  local rc='' old_rc='' cand='' existing=''
  if [ -z "${HOME:-}" ]; then
    warn 'HOME is not set; cannot write the XAI_API_KEY placeholder to a shell startup file.'
    dim "  export XAI_API_KEY=$BEARER_TOKEN"
    return 0
  fi

  if [ -n "${XAI_API_KEY:-}" ]; then
    dim 'XAI_API_KEY is already set in this shell; left unchanged.'
    dim '  Make sure it is also exported by your shell profile, or new terminals will ask Grok to sign in.'
    return 0
  fi

  rc=$(_rc_file)
  mkdir -p "$(dirname "$rc")" 2>/dev/null

  # A previous install recorded its rc file; when the shell changed since,
  # remove the stale block from the old file before writing the new one.
  if [ -f "$KEY_MARKER" ]; then
    old_rc=$(sed -n 's/^rc_file=//p' "$KEY_MARKER" | head -n 1)
    if [ -n "$old_rc" ] && [ "$old_rc" != "$rc" ] && _has_key_block "$old_rc" && _key_block_pristine "$old_rc"; then
      local orw='' otmp=''
      orw=$(_resolve_path "$old_rc")
      otmp="$orw.proxy429-tmp.$$"
      if _strip_key_block "$old_rc" > "$otmp" 2>/dev/null && mv -f "$otmp" "$orw"; then
        ok "Removed the previous XAI_API_KEY block from $old_rc (shell changed)"
      else
        rm -f "$otmp"
        warn "Could not remove the previous XAI_API_KEY block from $old_rc; leaving it alone."
      fi
    fi
  fi

  # Never add a second definition: a key a startup file already exports wins.
  for cand in "$rc" "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
    [ -f "$cand" ] || continue
    if _key_def_outside_block "$cand"; then
      existing="$cand"
      break
    fi
  done
  if [ -n "$existing" ]; then
    dim "XAI_API_KEY is already exported by $existing; left unchanged."
    return 0
  fi

  if _has_key_block "$rc" && ! _key_block_pristine "$rc"; then
    warn "The proxy429 XAI_API_KEY block in $rc has been edited since installation; left in place."
    dim "  Export XAI_API_KEY=$BEARER_TOKEN there yourself, or remove the block and re-run this install."
    return 0
  fi

  if ! _write_key_block "$rc"; then
    warn "Could not write the XAI_API_KEY placeholder to $rc; set it before starting Grok:"
    dim "  export XAI_API_KEY=$BEARER_TOKEN"
    return 0
  fi

  local marker_tmp="$KEY_MARKER.tmp.$$"
  if printf 'rc_file=%s\n' "$rc" > "$marker_tmp" && mv -f "$marker_tmp" "$KEY_MARKER"; then
    ok "XAI_API_KEY placeholder written to $rc (the proxy does not verify it)"
  else
    rm -f "$marker_tmp"
    warn "XAI_API_KEY was written to $rc but the restore marker could not be saved; remove the marked block by hand if you restore."
  fi
  dim "  New terminals pick it up automatically; in this terminal run: export XAI_API_KEY=$BEARER_TOKEN"
  dim "  (or run: source $rc)"
}

# Removes the block the install wrote, but only while it still carries the
# placeholder line; a recorded rc that no longer has it is searched among the
# usual startup files.
restore_api_key_block() {
  local rc="$1" cand='' found='' rw='' tmp=''
  if _has_key_block "$rc"; then
    found="$rc"
  else
    for cand in "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
      [ "$cand" = "$rc" ] && continue
      if _has_key_block "$cand"; then
        if [ -n "$found" ] && [ "$found" != "$cand" ]; then
          warn "The proxy429 XAI_API_KEY block appears in more than one startup file ($found, $cand); left in place."
          return 0
        fi
        found="$cand"
      fi
    done
  fi
  if [ -z "$found" ]; then
    dim "XAI_API_KEY block no longer present in $rc; nothing to remove."
    return 0
  fi
  if ! _key_block_pristine "$found"; then
    warn "The proxy429 XAI_API_KEY block in $found has been edited since installation; left in place."
    return 0
  fi
  rw=$(_resolve_path "$found")
  tmp="$rw.proxy429-tmp.$$"
  if _strip_key_block "$found" > "$tmp" 2>/dev/null && mv -f "$tmp" "$rw"; then
    ok "Removed the XAI_API_KEY placeholder block from $found"
  else
    rm -f "$tmp"
    die "Failed to remove the XAI_API_KEY block from $found; remove the marked block by hand and re-run restore."
  fi
}

# ---------------------------------------------------------------- legacy rc block cleanup (auto-review prompt type)

# Version 2.3.0 wrote a separate rc export block for GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE
# and recorded its rc path in auto-review-prompt-type. That variable is overridden by
# Grok's launcher from config.toml [auto_mode].prompt_type, which 2.4.0 writes instead.
# Restore-only: these helpers clean up a legacy block left by 2.3.0 when pristine.
PROMPT_BLOCK_OPEN='# >>> proxy429 grok auto-review prompt type >>>'
PROMPT_BLOCK_CLOSE='# <<< proxy429 grok auto-review prompt type <<<'
PROMPT_EXPORT_LINE="export GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE='$AUTO_PROMPT_TYPE'"
PROMPT_MARKER="$BACKUP_DIR/auto-review-prompt-type"

_has_prompt_block() {
  [ -f "$1" ] && grep -qF "$PROMPT_BLOCK_OPEN" "$1"
}

_prompt_block_pristine() {
  [ -f "$1" ] || return 1
  awk -v bo="$PROMPT_BLOCK_OPEN" -v bc="$PROMPT_BLOCK_CLOSE" -v want="$PROMPT_EXPORT_LINE" '
    $0 == bo { skip = 1; lines = 0; ok = 1; next }
    $0 == bc { if (skip) { skip = 0; if (ok && lines == 1) found = 1 } ; next }
    skip     { lines++; if ($0 != want) ok = 0; next }
    END      { exit(found ? 0 : 1) }
  ' "$1"
}

_strip_prompt_block() {
  awk -v bo="$PROMPT_BLOCK_OPEN" -v bc="$PROMPT_BLOCK_CLOSE" '
    $0 == bo { skip = 1; buf = ""; next }
    $0 == bc { if (skip) { skip = 0; buf = ""; next } }
    skip     { buf = buf $0 "\n"; next }
             { print }
    END      { if (skip && buf != "") printf "%s", buf }
  ' "$1"
}

restore_auto_review_prompt_block() {
  local rc="$1" cand='' found='' rw='' tmp=''
  if [ -n "$rc" ] && _has_prompt_block "$rc"; then
    found="$rc"
  else
    for cand in "$rc" "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
      [ -n "$cand" ] || continue
      [ -f "$cand" ] || continue
      if _has_prompt_block "$cand"; then
        if [ -n "$found" ] && [ "$found" != "$cand" ]; then
          warn "The proxy429 GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE block appears in more than one startup file ($found, $cand); left in place."
          return 0
        fi
        found="$cand"
      fi
    done
  fi
  if [ -z "$found" ]; then
    dim 'GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE block is no longer in a startup file; nothing to remove.'
    return 0
  fi
  if ! _prompt_block_pristine "$found"; then
    warn "The proxy429 GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE block in $found has been edited since installation; left in place."
    return 0
  fi
  rw=$(_resolve_path "$found")
  tmp="$rw.proxy429-tmp.$$"
  if _strip_prompt_block "$found" > "$tmp" 2>/dev/null && mv -f "$tmp" "$rw"; then
    if [ "${GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE:-}" = "$AUTO_PROMPT_TYPE" ]; then
      unset GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE
    fi
    ok "Removed the GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE block from $found (auto-review returns to Grok's default prompt)"
  else
    rm -f "$tmp"
    die "Failed to remove the GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE block from $found; remove the marked block by hand and re-run restore."
  fi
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

# String content of a TOML value for membership checks: "x" / 'x' returns x
# even with a comment after the closing quote; anything else is returned
# trimmed as-is.
_string_val() {
  local v rest
  v=$(_trim "$1")
  case "$v" in
    '"'*)
      rest="${v#\"}"
      case "$rest" in
        *'"'*) printf '%s' "${rest%%\"*}"; return ;;
      esac
      ;;
    "'"*)
      rest="${v#\'}"
      case "$rest" in
        *"'"*) printf '%s' "${rest%%\'*}"; return ;;
      esac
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

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
_valid_base() {
  local s="$1" rest host path i ch
  case "$s" in
    [hH][tT][tT][pP]://*) rest="${s:7}" ;;
    [hH][tT][tT][pP][sS]://*) rest="${s:8}" ;;
    *) return 1 ;;
  esac
  case "$rest" in ''|/*) return 1 ;; esac
  case "$rest" in */*) host="${rest%%/*}" ;; *) host="$rest" ;; esac
  [ -n "$host" ] || return 1
  for (( i=0; i<${#host}; i++ )); do
    ch="${host:i:1}"
    case "$ch" in
      [A-Za-z0-9.:-]|'['|']') ;;
      *) return 1 ;;
    esac
  done
  case "$rest" in
    */*)
      path="/${rest#*/}"
      for (( i=0; i<${#path}; i++ )); do
        ch="${path:i:1}"
        case "$ch" in
          [A-Za-z0-9._~/-]) ;;
          *) return 1 ;;
        esac
      done
      ;;
  esac
  return 0
}

_valid_int_range() {
  case "$1" in
    ''|*[!0-9]*) return 1 ;;
  esac
  [ "${#1}" -le 7 ] || return 1
  [ "$((10#$1))" -ge "$2" ] && [ "$((10#$1))" -le "$3" ]
}

resolve_window() {
  CTX_WINDOW="$((10#$DEFAULT_CTX))"
  COMPACT_PERCENT="$((10#$DEFAULT_COMPACT))"
  if [ -n "$BAKED_CONTEXT_WINDOW" ]; then
    _valid_int_range "$BAKED_CONTEXT_WINDOW" 4096 2000000 \
      || die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
    CTX_WINDOW="$((10#$BAKED_CONTEXT_WINDOW))"
  fi
  if [ -n "$BAKED_COMPACT_PERCENT" ]; then
    _valid_int_range "$BAKED_COMPACT_PERCENT" 1 99 \
      || die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
    COMPACT_PERCENT="$((10#$BAKED_COMPACT_PERCENT))"
  fi
  dim "Context window $CTX_WINDOW, compact at $COMPACT_PERCENT%"
}

# Enumerate the model ids Grok Build's built-in catalog currently lists. A
# throwaway GROK_HOME with remote_fetch off and a dummy key keeps the call
# offline and independent of the user's config; the ids come from the
# human-readable "grok models" output ("  * <model-id> (default)", "  - <model-id-b>").
# Returns non-zero when grok is missing, exits non-zero, or lists nothing; the
# caller warns and skips only the per-model context_window writes.
_enumerate_models() {
  MODEL_IDS=' '
  MODEL_COUNT=0
  command -v grok >/dev/null 2>&1 || return 1
  local tmp_home out ids esc id
  tmp_home=$(mktemp -d "${TMPDIR:-/tmp}/proxy429-grok-home.XXXXXX" 2>/dev/null) || return 1
  if ! printf '[features]\nremote_fetch = false\n' > "$tmp_home/config.toml"; then
    rm -rf "$tmp_home"
    return 1
  fi
  if ! out=$(GROK_HOME="$tmp_home" XAI_API_KEY=proxy429 grok models 2>/dev/null); then
    rm -rf "$tmp_home"
    return 1
  fi
  rm -rf "$tmp_home"
  esc=$(printf '\033')
  ids=$(printf '%s\n' "$out" | awk -v esc="$esc" '
    {
      line = $0
      gsub(esc "\\[[0-9;]*m", "", line)
      sub(/^[ \t]+/, "", line)
      if (line ~ /^[*-][ \t]+[A-Za-z0-9._-]+([ \t]|$)/) {
        sub(/^[*-][ \t]+/, "", line)
        sub(/[ \t].*$/, "", line)
        if (!(line in seen)) { seen[line] = 1; print line }
      }
    }')
  while IFS= read -r id; do
    [ -n "$id" ] || continue
    case "$id" in
      *[!A-Za-z0-9._-]*) continue ;;
    esac
    _has_id "$id" "$MODEL_IDS" && continue
    MODEL_IDS="$MODEL_IDS$id "
    MODEL_COUNT=$((MODEL_COUNT+1))
  done <<EOF
$ids
EOF
  [ "$MODEL_COUNT" -gt 0 ]
}

# ---------------------------------------------------------------- restore (menu 2)

do_restore() {
  head1 'Restore the pre-install Grok config (the backup taken at first install)'
  [ -d "$BACKUP_DIR" ] || die "Backup directory not found:
  $BACKUP_DIR
Nothing to restore - this script was probably never run, or was already restored."

  local had_config=0
  [ -f "$BACKUP_CONFIG" ] && had_config=1

  local key_rc=''
  if [ -f "$KEY_MARKER" ]; then
    key_rc=$(sed -n 's/^rc_file=//p' "$KEY_MARKER" | head -n 1)
  fi
  local prompt_rc='' had_prompt_marker=0
  if [ -f "$PROMPT_MARKER" ]; then
    had_prompt_marker=1
    prompt_rc=$(sed -n 's/^rc_file=//p' "$PROMPT_MARKER" | head -n 1)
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
  if [ -n "$key_rc" ]; then
    info "  $n. Remove the XAI_API_KEY placeholder block from $key_rc (only while it still carries the placeholder)"; n=$((n+1))
  fi
  if [ "$had_prompt_marker" -eq 1 ]; then
    local prompt_label="$prompt_rc"
    [ -n "$prompt_label" ] || prompt_label='the shell startup file'
    info "  $n. Remove the legacy GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE rc block from $prompt_label (only while unchanged)"; n=$((n+1))
  fi
  info "  $n. Delete backup directory $BACKUP_DIR"
  info ''

  local ans=''
  read_tty ans 'Proceed with restore? Type y to continue, anything else to cancel: '
  ans=$(_trim "$ans")
  case "$ans" in
    y|Y|[yY][eE][sS]) ;;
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

  # The install writes the placeholder XAI_API_KEY block into the shell rc
  # file and records the path with a marker inside the backup directory;
  # remove it again (only while it still carries the placeholder line), then
  # drop the backup directory.
  if [ -n "$key_rc" ]; then
    restore_api_key_block "$key_rc"
  fi
  if [ "$had_prompt_marker" -eq 1 ]; then
    restore_auto_review_prompt_block "$prompt_rc"
  fi

  rm -rf "$BACKUP_DIR"
  ok 'backup directory cleaned up'

  info ''
  ok 'Restore complete; Grok config is back to its pre-install state.'
  if [ -n "$key_rc" ] || [ "$had_prompt_marker" -eq 1 ]; then
    dim 'Open a new terminal (or source the rc file) for XAI_API_KEY changes to take effect.'
  fi
  info ''
  warn 'Fully quit Grok and its background service, then start Grok again for this to take effect (config.toml and prompt_type are read at startup)'
  exit 0
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [endpoints] xai_api_base_url points at the proxy, any
# [endpoints] models_base_url (including one written by earlier versions of this
# script) is removed (its presence would empty Grok's built-in model catalog),
# [features] remote_fetch is set to false, model entries and [models] default/web_search left behind by
# earlier versions of this script are removed (values the pre-install backup had
# are restored), [session] auto_compact_threshold_percent and a
# [model."<id>"] context_window for every enumerated built-in model are written,
# and with the cache-friendly option baked in [compaction.pruning]
# retained = "after_request" is set. All other content is preserved (the whole
# file is rewritten: UTF-8 without BOM, LF line endings).
do_install() {
  head1 'Configuring Grok for the proxy (addresses and context-window settings; the model picker keeps Grok'\''s native catalog)'

  # ---- proxy address (the real upstream key lives in the proxy config; no API key needed here)

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant: the address is baked in for the current config; skip the prompt
    BASE_URL="$BAKED_BASE_URL"
  elif [ -z "$BASE_URL" ]; then
    _ask_base_url
  fi
  BASE_URL=$(_trim "$BASE_URL")
  while [ "${BASE_URL%/}" != "$BASE_URL" ]; do BASE_URL="${BASE_URL%/}"; done
  _valid_base "$BASE_URL" || die 'Invalid base_url (expected http(s)://host[:port][/path], no quotes, backslashes or spaces).'

  resolve_window

  # ---- built-in model ids (per-model context windows)
  # Enumeration failure must not abort the install: the address, the feature
  # switch and the session-wide compact threshold are still worth writing.
  if ! _enumerate_models; then
    warn 'Could not list Grok'\''s built-in models (grok models is missing, failed, or listed nothing); per-model context_window writes are skipped. The session-wide compact threshold is still written.'
  fi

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
    _b_first=1
    while IFS= read -r __l || [ -n "$__l" ]; do
      if [ "$_b_first" -eq 1 ]; then _b_first=0; __l="${__l#$'\xef\xbb\xbf'}"; fi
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
      if [ "$NLINES" -eq 0 ]; then __l="${__l#$'\xef\xbb\xbf'}"; fi
      __l="${__l%$'\r'}"   # normalize CRLF configs to LF before processing
      LINES[$NLINES]="$__l"; NLINES=$((NLINES+1))
    done < "$CONFIG_PATH"
    # Mirror the ps1 reader's TrimEnd("`n"): drop trailing blank lines so appended
    # tables are separated identically in both variants.
    while [ "$NLINES" -gt 0 ] && [ -z "${LINES[$((NLINES-1))]}" ]; do
      NLINES=$((NLINES-1))
    done
  fi

  # ---- managed id set from the previous manifest. This version never records the
  # window tables it writes (keyed by the client's own ids, rewritten in place);
  # only ids an earlier script version recorded are used once to remove what it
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
  # session-wide compact threshold: [session] auto_compact_threshold_percent
  IN_SESSION=0
  SESSION_FOUND=0
  SEEN_AUTOCOMPACT=0
  SESSION_CONFLICT=''   # non-empty: the config defines session implicitly; appending would be invalid TOML
  SESSION_WARN=''
  # auto-review prompt type: [auto_mode] prompt_type = "bare_instructions"
  IN_AUTO_MODE=0
  AUTO_MODE_FOUND=0
  SEEN_PROMPT_TYPE=0
  AUTO_MODE_CONFLICT=''   # non-empty: the config defines auto_mode implicitly; appending would be invalid TOML
  AUTO_PROMPT_WARN=''
  # per-model context windows: [model."<id>"] context_window for each enumerated id
  IN_MODEL_TABLE=0
  IN_MODEL_WINDOW=''    # enumerated id of the [model."<id>"] table being scanned
  SEEN_CONTEXT_WINDOW=0
  MODEL_SEEN=' '
  MODEL_CONFLICT=' '
  APPLIED_MODELS=' '
  APPLIED_COUNT=0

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
    if [ "$IN_SESSION" -eq 1 ] && [ "$SEEN_AUTOCOMPACT" -eq 0 ]; then
      out_add "auto_compact_threshold_percent = $COMPACT_PERCENT"
      SEEN_AUTOCOMPACT=1
      rep_add "Added session.auto_compact_threshold_percent = $COMPACT_PERCENT"
    fi
    if [ "$IN_AUTO_MODE" -eq 1 ] && [ "$SEEN_PROMPT_TYPE" -eq 0 ]; then
      out_add 'prompt_type = "bare_instructions"'
      SEEN_PROMPT_TYPE=1
      rep_add 'Added auto_mode.prompt_type = "bare_instructions"'
    fi
    if [ -n "$IN_MODEL_WINDOW" ] && [ "$SEEN_CONTEXT_WINDOW" -eq 0 ]; then
      out_add "context_window = $CTX_WINDOW"
      SEEN_CONTEXT_WINDOW=1
      rep_add "Added model.\"$IN_MODEL_WINDOW\" context_window = $CTX_WINDOW"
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
      IN_SESSION=0
      IN_AUTO_MODE=0
      IN_MODEL_TABLE=0
      IN_MODEL_WINDOW=''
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
      # the id has no dot (a bare dotted key like [model.<model-id>] is a nested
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
      elif [ "$hdr" = 'session' ]; then
        IN_SESSION=1
        SESSION_FOUND=1
        SEEN_AUTOCOMPACT=0
      elif [ "$hdr" = 'auto_mode' ]; then
        IN_AUTO_MODE=1
        AUTO_MODE_FOUND=1
        SEEN_PROMPT_TYPE=0
      elif [ "$hdr" = 'model' ]; then
        IN_MODEL_TABLE=1
      fi
      # Existing [model."<id>"] tables for the enumerated built-in models: only
      # the literal quoted header denotes that key (a bare model.<model-id> is a
      # nested table, not the literal id).
      if [ "$managed_hit" -eq 0 ] && [ -n "$entry_id" ] && _has_id "$entry_id" "$MODEL_IDS"; then
        case "$raw_hdr" in
          "model.\"$entry_id\"") IN_MODEL_WINDOW="$entry_id" ;;
          "model.$entry_id")
            case "$entry_id" in *.*) ;; *) IN_MODEL_WINDOW="$entry_id" ;; esac ;;
        esac
        if [ -n "$IN_MODEL_WINDOW" ]; then
          SEEN_CONTEXT_WINDOW=0
          _has_id "$entry_id" "$MODEL_SEEN" || MODEL_SEEN="$MODEL_SEEN$entry_id "
        fi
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

    # Same implicit-definition danger for the window edits: a top-level
    # 'session'/'model' assignment or dotted key defines that table, so a later
    # explicit header would be invalid TOML. Skip only that edit and warn
    # instead of refusing the whole install.
    if [ "$SEEN_HEADER" -eq 0 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      _tp=$(_key_path "$trimmed")
      case "$_tp" in
        session|session.*)
          SESSION_CONFLICT="config.toml defines '$trimmed' before any table header, which makes an explicit [session] table invalid TOML" ;;
      esac
      case "$_tp" in
        auto_mode|auto_mode.*)
          AUTO_MODE_CONFLICT="config.toml defines '$trimmed' before any table header, which makes an explicit [auto_mode] table invalid TOML" ;;
      esac
      if [ "$_tp" = 'model' ]; then
        for id in $MODEL_IDS; do
          _has_id "$id" "$MODEL_CONFLICT" || MODEL_CONFLICT="$MODEL_CONFLICT$id "
        done
      else
        for id in $MODEL_IDS; do
          case "$_tp" in
            "model.$id"|"model.$id".*)
              _has_id "$id" "$MODEL_CONFLICT" || MODEL_CONFLICT="$MODEL_CONFLICT$id " ;;
          esac
        done
      fi
    fi
    if [ "$IN_MODEL_TABLE" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      _rp=$(_key_path "$trimmed")
      for id in $MODEL_IDS; do
        case "$_rp" in
          "$id"|"$id".*)
            _has_id "$id" "$MODEL_CONFLICT" || MODEL_CONFLICT="$MODEL_CONFLICT$id " ;;
        esac
      done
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

    if [ "$IN_SESSION" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        auto_compact_threshold_percent)
          oldv=$(_val_of "$trimmed")
          newv="$COMPACT_PERCENT"
          consume_block
          out_add "auto_compact_threshold_percent = $newv"
          SEEN_AUTOCOMPACT=1
          if [ "$oldv" != "$newv" ]; then
            rep_add "Rewrote session.auto_compact_threshold_percent: $(truncate_val "$oldv") -> $newv"
          else
            rep_add "Kept session.auto_compact_threshold_percent = $newv"
          fi
          continue
          ;;
      esac
    fi
    if [ "$IN_AUTO_MODE" -eq 1 ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        prompt_type)
          oldv=$(_val_of "$trimmed")
          newv='"bare_instructions"'
          consume_block
          out_add "prompt_type = $newv"
          SEEN_PROMPT_TYPE=1
          if [ "$oldv" != "$newv" ]; then
            rep_add "Rewrote auto_mode.prompt_type: $(truncate_val "$oldv") -> $newv"
          else
            rep_add "Kept auto_mode.prompt_type = $newv"
          fi
          continue
          ;;
      esac
    fi

    if [ -n "$IN_MODEL_WINDOW" ] && [ -z "$_mlstate" ] && [ "$_depth" -eq 0 ]; then
      k=$(_key_of "$line")
      case "$k" in
        context_window)
          oldv=$(_val_of "$trimmed")
          newv="$CTX_WINDOW"
          consume_block
          out_add "context_window = $newv"
          SEEN_CONTEXT_WINDOW=1
          if [ "$oldv" != "$newv" ]; then
            rep_add "Rewrote model.\"$IN_MODEL_WINDOW\" context_window: $(truncate_val "$oldv") -> $newv"
          else
            rep_add "Kept model.\"$IN_MODEL_WINDOW\" context_window = $newv"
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

  # cache=0: undo the cache-friendly edit a previous run made. Only the value this script writes is
  # touched (a user's own retained survives), and the header goes only when the table would be left
  # with nothing but blank lines - any other key or comment keeps it.
  CACHE_REMOVED=''   # '' / 'key' / 'table' (for the closing summary)
  if [ "$CACHE_OFF" -eq 1 ]; then
    _hidx=-1
    _i=0
    while [ "$_i" -lt "$NOUT" ]; do
      _t=$(_trim "${OUT[$_i]}")
      case "$_t" in
        '['*)
          _t="${_t%%]*}"
          while [ "${_t#[}" != "$_t" ]; do _t="${_t#[}"; done
          _t=$(_trim "$_t")
          _t=$(printf '%s' "$_t" | tr -d '"'"'" | tr -d '[:space:]')
          if [ "$_t" = 'compaction.pruning' ]; then _hidx=$_i; break; fi
          ;;
      esac
      _i=$((_i+1))
    done
    if [ "$_hidx" -ge 0 ]; then
      _end=$NOUT
      _i=$((_hidx+1))
      while [ "$_i" -lt "$NOUT" ]; do
        case "$(_trim "${OUT[$_i]}")" in '['*) _end=$_i; break ;; esac
        _i=$((_i+1))
      done
      _drop=' '
      _others=0
      _i=$((_hidx+1))
      while [ "$_i" -lt "$_end" ]; do
        _t=$(_trim "${OUT[$_i]}")
        if [ -n "$_t" ]; then
          _k=$(_key_of "${OUT[$_i]}")
          _v=''
          [ "$_k" = 'retained' ] && _v=$(_val_of "$_t")
          if [ "$_v" = '"after_request"' ] || [ "$_v" = "'after_request'" ]; then
            _drop="$_drop$_i "
          else
            _others=$((_others+1))
          fi
        fi
        _i=$((_i+1))
      done
      if [ "$_drop" != ' ' ]; then
        # keep the blank line that separated the table from the previous section (it becomes the
        # separator below); a table that was the last thing in the file leaves a trailing blank
        _hstart=$_hidx
        # delete from the end so the indices still pending stay valid (bash 3.2 has no portable array rebuild here)
        _i=$((NOUT-1))
        while [ "$_i" -ge 0 ]; do
          _should=0
          if [ "$_others" -eq 0 ]; then
            if [ "$_i" -ge "$_hstart" ] && [ "$_i" -lt "$_end" ]; then _should=1; fi
          else
            case "$_drop" in *" $_i "*) _should=1 ;; esac
          fi
          if [ "$_should" -eq 1 ]; then
            _j=$_i
            while [ "$_j" -lt "$((NOUT-1))" ]; do OUT[$_j]="${OUT[$((_j+1))]}"; _j=$((_j+1)); done
            NOUT=$((NOUT-1))
          fi
          _i=$((_i-1))
        done
        if [ "$_others" -eq 0 ]; then
          while [ "$NOUT" -gt 0 ] && [ -z "$(_trim "${OUT[$((NOUT-1))]}")" ]; do NOUT=$((NOUT-1)); done
          CACHE_REMOVED='table'
          rep_add 'Removed [compaction.pruning] (cache-friendly off; the table held only retained)'
        else
          CACHE_REMOVED='key'
          rep_add 'Removed compaction.pruning.retained (cache-friendly off; other keys kept)'
        fi
      fi
    fi
  fi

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

  # Session-wide compact threshold: [session] auto_compact_threshold_percent.
  # An existing [session] table was handled in the scan; without one, append -
  # unless the config defines session implicitly (then skip + warn).
  if [ "$SESSION_FOUND" -eq 0 ]; then
    if [ -n "$SESSION_CONFLICT" ]; then
      SESSION_WARN="Compact-threshold edit skipped: $SESSION_CONFLICT. Fix the config and re-run if you want it."
    else
      out_add ''
      out_add '[session]'
      out_add "auto_compact_threshold_percent = $COMPACT_PERCENT"
      rep_add "Added [session] auto_compact_threshold_percent = $COMPACT_PERCENT"
    fi
  fi

  # Auto-review prompt type: [auto_mode] prompt_type = "bare_instructions".
  # Written on every install, independent of cache-friendly. Restore reverts it
  # together with config.toml from the pre-install backup.
  if [ "$AUTO_MODE_FOUND" -eq 0 ]; then
    if [ -n "$AUTO_MODE_CONFLICT" ]; then
      AUTO_PROMPT_WARN="Auto-review prompt-type edit skipped: $AUTO_MODE_CONFLICT. Fix the config and re-run if you want it."
    else
      out_add ''
      out_add '[auto_mode]'
      out_add 'prompt_type = "bare_instructions"'
      rep_add 'Added [auto_mode] prompt_type = "bare_instructions" (auto-review omits the recent conversation)'
    fi
  fi

  # Per-model context windows for every enumerated built-in id: existing
  # [model."<id>"] tables were rewritten in the scan; missing ones are appended
  # as explicit quoted headers (a bare model.<model-id> would be a nested table,
  # not the literal model id). [models] is never written.
  for id in $MODEL_IDS; do
    if _has_id "$id" "$MODEL_SEEN"; then
      APPLIED_MODELS="$APPLIED_MODELS$id "
      APPLIED_COUNT=$((APPLIED_COUNT+1))
      continue
    fi
    if _has_id "$id" "$MODEL_CONFLICT"; then
      warn "Context-window edit skipped for model '$id': config.toml already defines that table implicitly; fix the config and re-run if you want it."
      continue
    fi
    out_add ''
    out_add "[model.\"$id\"]"
    out_add "context_window = $CTX_WINDOW"
    rep_add "Added [model.\"$id\"] context_window = $CTX_WINDOW"
    APPLIED_MODELS="$APPLIED_MODELS$id "
    APPLIED_COUNT=$((APPLIED_COUNT+1))
  done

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
  # The managed id set is emptied on purpose: the window tables this version
  # writes are keyed by the client's own model ids and rewritten in place, and a
  # stale id set would delete a [model.<id>] section the user creates afterwards
  # by hand. Written atomically (tmp + mv) like the config:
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
  if [ -n "$SESSION_WARN" ]; then warn "$SESSION_WARN"; fi
  if [ -n "$AUTO_PROMPT_WARN" ]; then warn "$AUTO_PROMPT_WARN"; fi
  ok "config.toml written: $CONFIG_PATH"
  dim "  base_url = $BASE_URL"
  dim '  [endpoints] xai_api_base_url -> the proxy (chat lane and built-in web search; Grok keeps its built-in model catalog)'
  dim '  [features] remote_fetch = false (Grok keeps its own model catalog; the /model picker shows native grok ids)'
  if [ "$CACHE_FRIENDLY" -eq 1 ] && { [ "$PRUNING_FOUND" -eq 1 ] || [ -z "$PRUNING_CONFLICT" ]; }; then
    dim '  [compaction.pruning] retained = "after_request" (cache-friendly: prompts below half the context window keep their cached prefix)'
  fi
  if [ "$CACHE_REMOVED" = 'table' ]; then
    dim '  [compaction.pruning] removed (cache-friendly off; the table held only retained)'
  elif [ "$CACHE_REMOVED" = 'key' ]; then
    dim '  [compaction.pruning] retained removed (cache-friendly off; other keys kept)'
  elif [ "$CACHE_OFF" -eq 1 ]; then
    dim '  [compaction.pruning] already clean (cache-friendly off; nothing to remove)'
  fi
  if [ "$SESSION_FOUND" -eq 1 ] || [ -z "$SESSION_CONFLICT" ]; then
    dim "  [session] auto_compact_threshold_percent = $COMPACT_PERCENT (compact at this percentage of a model's context window)"
  fi
  if [ "$AUTO_MODE_FOUND" -eq 1 ] || [ -z "$AUTO_MODE_CONFLICT" ]; then
    dim '  [auto_mode] prompt_type = "bare_instructions" (Auto permission review omits the recent conversation)'
  fi
  if [ "$MODEL_COUNT" -gt 0 ]; then
    if [ "$APPLIED_COUNT" -gt 0 ]; then
      _lst=''
      for id in $APPLIED_MODELS; do
        if [ -z "$_lst" ]; then _lst="$id"; else _lst="$_lst, $id"; fi
      done
      dim "  [model.*] context_window = $CTX_WINDOW on $APPLIED_COUNT built-in models: $_lst"
    fi
    dim '  Re-run this install after upgrading Grok so newly added built-in models also get the context window.'
  fi
  info ''
  ok 'Configuration complete.'

  # Grok needs a credential even though the proxy is the one that holds the
  # real upstream key: without any XAI_API_KEY it opens its grok.com browser
  # sign-in on first launch. The proxy accepts any non-empty value.
  info ''
  persist_api_key

  # [auto_mode] prompt_type was written into config.toml above; no rc export block is needed.
  info ''
  warn 'Fully quit Grok and its background service, then start Grok again for this to take effect (config.toml and prompt_type are read by Grok and its background review service at startup)'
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

  if [ "$BAKED_ACTION" = 'restore' ]; then
    # web-console variant (restore): skip the menu and go straight to restore
    do_restore
  fi

  if [ -n "$BAKED_BASE_URL" ]; then
    # web-console variant (install/update): the address is baked in, run without
    # prompts (old console URLs may also carry model/catalog/search/native
    # parameters; they are ignored - this version sets no default model)
    ok 'Installing from the web-console command (the address is baked in)'
    do_install
    exit 0
  fi

  info ''
  info 'Choose an action:'
  info '  1. Write the proxy config (Grok keeps its built-in model names)'
  info '  2. Restore the pre-install backup (discards edits made after installation)'
  info ''

  CHOICE=''
  ATTEMPT=0
  while :; do
    read_tty CHOICE 'Enter 1 / 2: '
    CHOICE=$(_trim "$CHOICE")
    case "$CHOICE" in
      1|2) break ;;
    esac
    ATTEMPT=$((ATTEMPT+1))
    [ "$ATTEMPT" -ge 3 ] && die 'Invalid choice; exiting (no files were modified).'
    warn 'Invalid input; please enter 1 or 2.'
  done

  case "$CHOICE" in
    1) _ask_base_url ;;
    2) do_restore ;;
  esac

  do_install
}

main
exit 0
}
