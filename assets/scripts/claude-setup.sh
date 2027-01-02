#!/usr/bin/env bash
# Claude Code <-> Proxy429 one-click setup (macOS / Linux)
#
# Usage:
#   bash ./claude-setup.sh
#   (usually without saving to disk: the web console Claude Code panel gives you
#     bash <(curl -fsSL <proxy-address>/__claudesetup.sh?...)
#   with the address and the context-window settings baked in for the current
#   config - the install runs without prompts; the restore variant asks for
#   confirmation)
#
# The script has exactly two actions:
#   1. Write the proxy config (Claude Code keeps its own built-in model names)
#   2. Restore the pre-install state
#
# Install appends a marked block to the user's shell rc file
# (~/.zshrc for zsh, ~/.bashrc for bash, ~/.profile otherwise):
#
#   # >>> proxy429 claude code setup >>>
#   export ANTHROPIC_BASE_URL='<proxy address>'
#   export ANTHROPIC_AUTH_TOKEN='proxy429'
#   export CLAUDE_CODE_AUTO_COMPACT_WINDOW='<floor(ctx * percent / 100)>'
#   # <<< proxy429 claude code setup <<<
#
# The proxy does not verify the client token (each route's api field injects
# the real upstream key), so the token is a placeholder and there is no key
# prompt. ANTHROPIC_MODEL is never written: the console has no default-model
# choice any more, Claude Code keeps choosing its own built-in model names.
# If ANTHROPIC_MODEL is already set, the script prints a warning and leaves it
# alone (a value exported by an older version of this script disappears with
# its block when the block is rewritten or removed).
#
# The context window (default 262144) and the compact threshold (default 95%)
# come baked from the console or from the script's defaults; the window
# environment variable is their floor(product / 100).
#
# The first install records the rc file path in
# ~/.claude/backup-proxy429/manifest.txt; the restore variant removes the
# block again (other lines in the rc file are preserved) and deletes the
# backup directory. If the recorded file no longer holds the block, restore
# also checks the usual startup files (~/.zshrc, ~/.bashrc, ~/.bash_profile,
# ~/.profile). Rerunning the install replaces the block in place.
# A symlinked rc file (dotfiles managers) is written through to its target,
# so the link itself survives.
#
# Prompts read piped stdin first (printf 'y\n' | bash ./claude-setup.sh),
# then /dev/tty - curl | bash and bash <(curl ...) both work.
#
# Note: if ANTHROPIC_API_KEY is set, Claude Code may authenticate with the
# x-api-key header instead; upstreams that only accept Authorization: Bearer
# (such as Volcengine ARK) return 401 to that - the script warns and leaves it
# alone (unset it in your rc file yourself if you do not need it).

set -uo pipefail

# ============================================================================
# FORBIDDEN - HARD USER RULE / 硬性规则
# 严禁把模型名字显式写到编程工具的配置里
# NEVER write any model name explicitly into a coding tool's configuration.
# The coding tool must keep its OWN built-in model names. This script may only
# configure connectivity (base_url / token / context window). Writing a model
# name, a default model, a model pin or a model list here is a regression - do
# not do it, ever.
# ============================================================================

# The whole script is wrapped in { }: bash reads the entire block before
# executing, so Ctrl+C under bash <(curl ...) does not make curl report (23).
{

trap 'printf "\nCancelled.\n"; exit 130' INT

SCRIPT_VERSION='2.0.0'
DEFAULT_BASE_URL='http://127.0.0.1:8080'
DEFAULT_CTX='262144'
DEFAULT_COMPACT='95'
BACKUP_DIRNAME='backup-proxy429'
BEARER_TOKEN='proxy429'   # placeholder; the proxy does not verify it

BLOCK_OPEN='# >>> proxy429 claude code setup >>>'
BLOCK_CLOSE='# <<< proxy429 claude code setup <<<'

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); non-empty values
# skip the corresponding prompts, so paste-and-run works. BAKED_ACTION =
# restore goes straight to restore; otherwise the install runs
# non-interactively when the address is baked.
BAKED_BASE_URL=''
BAKED_CONTEXT_WINDOW=''
BAKED_COMPACT_PERCENT=''
BAKED_ACTION=''

ABORT_SENTINEL='__PROXY429_SETUP_ABORT__'

CLAUDE_HOME_DIR="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
BACKUP_DIR="$CLAUDE_HOME_DIR/$BACKUP_DIRNAME"
MANIFEST="$BACKUP_DIR/manifest.txt"

BASE_URL=''                # asked at install time or baked in
CTX_WINDOW=''              # context window from the console or the default
COMPACT_PERCENT=''         # compact threshold from the console or the default
AUTO_COMPACT_WINDOW=''     # floor(CTX_WINDOW * COMPACT_PERCENT / 100)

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
head2() { printf '\n%s%s%s\n' "$C_B" "$*" "$C_RST"; }
die() {
  printf '\n%s[X] %s%s\n' "$C_RED" "$*" "$C_RST"
  exit 1
}

_trim() {
  local s="$1"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

# Read user input: when stdin is a pipe (printf ... | bash, automated tests)
# read stdin first; otherwise read /dev/tty. Works for both curl | bash and
# bash <(curl ...).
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
  printf -v "$__var" '%s' "$__ans"
}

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
  [ ${#1} -le 7 ] || return 1
  [ "$((10#$1))" -ge "$2" ] && [ "$((10#$1))" -le "$3" ]
}

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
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
  AUTO_COMPACT_WINDOW=$(( CTX_WINDOW * COMPACT_PERCENT / 100 ))
  dim "Context window $CTX_WINDOW, compact at $COMPACT_PERCENT% -> CLAUDE_CODE_AUTO_COMPACT_WINDOW=$AUTO_COMPACT_WINDOW"
}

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

_has_block() {
  [ -f "$1" ] && grep -qF "$BLOCK_OPEN" "$1"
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

# Prints $1 without the marked block. A truncated file (opening marker with no
# closing one) must not swallow the rest of the file: the buffered content is
# printed at EOF with only the unmatched marker dropped.
_strip_block() {
  awk -v bo="$BLOCK_OPEN" -v bc="$BLOCK_CLOSE" '
    $0 == bo { skip = 1; buf = ""; next }
    $0 == bc { if (skip) { skip = 0; buf = ""; next } }
    skip     { buf = buf $0 "\n"; next }
             { print }
    END      { if (skip && buf != "") printf "%s", buf }
  ' "$1"
}

# ---------------------------------------------------------------- restore

do_restore() {
  head2 'Restore: remove the proxy429 block from your shell rc file'
  local rc=''
  if [ -f "$MANIFEST" ]; then
    rc=$(sed -n 's/^rc_file=//p' "$MANIFEST" | head -n 1)
  fi
  if [ -z "$rc" ]; then
    rc=$(_rc_file)
  fi

  # The recorded rc may be stale (manifest lost, shell changed): also look in
  # the usual startup files, and never claim success while a block may still
  # be stranded in a file we know about.
  local found='' cand=''
  if _has_block "$rc"; then
    found="$rc"
  else
    for cand in "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
      [ "$cand" = "$rc" ] && continue
      if _has_block "$cand"; then
        if [ -n "$found" ] && [ "$found" != "$cand" ]; then
          warn "The proxy429 block appears in more than one startup file ($found, $cand)."
          warn 'Remove it by hand from the files you want cleaned, then rerun restore.'
          info 'Nothing was modified.'
          return 0
        fi
        found="$cand"
      fi
    done
  fi

  if [ -z "$found" ] && [ ! -d "$BACKUP_DIR" ]; then
    warn "No proxy429 block found in $rc or the usual startup files, and $BACKUP_DIR does not exist."
    info 'Nothing to restore.'
    return 0
  fi

  info ''
  if [ -n "$found" ]; then
    info "Remove the proxy429 block from $found and delete the backup directory?"
    dim  'Lines that are not part of the block are preserved.'
  else
    info "No proxy429 block found in $rc or the usual startup files; clean up the backup directory only?"
  fi
  local ans=''
  read_tty ans 'Type y to continue, anything else to cancel: '
  ans=$(_trim "$ans")
  case "$ans" in
    y|Y|[yY][eE][sS]) : ;;
    *) info 'Cancelled; no files were modified.'; return 0 ;;
  esac

  if [ -n "$found" ]; then
    local rw='' tmp=''
    rw=$(_resolve_path "$found")
    tmp="$rw.proxy429-tmp.$$"
    _strip_block "$found" > "$tmp" || die "Failed to write $tmp"
    mv -f "$tmp" "$rw" || die "Failed to replace $found"
    if _has_block "$found"; then
      die "Block still present in $found after the rewrite; restore the file from $BACKUP_DIR manually."
    fi
    ok "Removed the proxy429 block from $found"
  fi
  if [ -d "$BACKUP_DIR" ]; then
    rm -rf "$BACKUP_DIR"
    ok 'backup directory cleaned up'
  fi
  info ''
  ok 'Restore complete; new terminals no longer point Claude Code at the proxy.'
  dim 'Open a new terminal (or close this one) for the change to take effect.'
}

# ---------------------------------------------------------------- install / update

do_install() {
  local rc=''
  rc=$(_rc_file)
  mkdir -p "$BACKUP_DIR" || die "Cannot create $BACKUP_DIR"
  mkdir -p "$(dirname "$rc")" || die "Cannot create $(dirname "$rc")"

  # A previous install recorded its rc file; when the shell changed since,
  # remove the stale block from the old file before writing the new one.
  if [ -f "$MANIFEST" ]; then
    local oldrc=''
    oldrc=$(sed -n 's/^rc_file=//p' "$MANIFEST" | head -n 1)
    if [ -n "$oldrc" ] && [ "$oldrc" != "$rc" ] && _has_block "$oldrc"; then
      local oldrw='' otmp=''
      oldrw=$(_resolve_path "$oldrc")
      otmp="$oldrw.proxy429-tmp.$$"
      if _strip_block "$oldrc" > "$otmp"; then
        mv -f "$otmp" "$oldrw" || die "Failed to replace $oldrc"
        ok "Removed the previous proxy429 block from $oldrc (shell changed)"
      else
        rm -f "$otmp"
        warn "Could not remove the previous block from $oldrc; leaving it alone."
      fi
    fi
  fi

  local manifest_tmp="$MANIFEST.proxy429-tmp.$$"
  printf 'format=rc-v1\nrc_file=%s\n' "$rc" > "$manifest_tmp" || die "Cannot write $manifest_tmp"
  mv -f "$manifest_tmp" "$MANIFEST" || die "Cannot write $MANIFEST"
  [ "$(sed -n 's/^rc_file=//p' "$MANIFEST" | head -n 1)" = "$rc" ] \
    || die "manifest readback mismatch at $MANIFEST; the rc file was not touched."

  # Rewrite the rc file: strip any previous block, append a fresh one.
  local rw='' tmp=''
  rw=$(_resolve_path "$rc")
  tmp="$rw.proxy429-tmp.$$"
  if [ -f "$rc" ]; then
    _strip_block "$rc" > "$tmp" || die "Failed to read $rc - nothing was written."
  else
    : > "$tmp" || die "Failed to write $tmp"
  fi
  {
    printf '%s\n' "$BLOCK_OPEN"
    printf "export ANTHROPIC_BASE_URL='%s'\n" "$BASE_URL"
    printf "export ANTHROPIC_AUTH_TOKEN='%s'\n" "$BEARER_TOKEN"
    printf "export CLAUDE_CODE_AUTO_COMPACT_WINDOW='%s'\n" "$AUTO_COMPACT_WINDOW"
    printf '%s\n' "$BLOCK_CLOSE"
  } >> "$tmp" || die "Failed to write $tmp"
  mv -f "$tmp" "$rw" || die "Failed to replace $rc"
  if [ "$(grep -cF "$BLOCK_OPEN" "$rc")" != '1' ]; then
    die "Block readback mismatch in $rc (expected exactly one); a sync client may be interfering with files in this directory."
  fi

  ok "Wrote the proxy429 block to $rc"
  info "  ANTHROPIC_BASE_URL=$BASE_URL"
  info "  ANTHROPIC_AUTH_TOKEN=$BEARER_TOKEN (placeholder; the proxy injects the real key)"
  info "  CLAUDE_CODE_AUTO_COMPACT_WINDOW=$AUTO_COMPACT_WINDOW"

  if [ -n "${ANTHROPIC_MODEL:-}" ]; then
    warn "ANTHROPIC_MODEL is set ('$ANTHROPIC_MODEL'): Claude Code will use that model name instead of its built-in default; this script leaves it untouched."
  fi
  if [ -n "${ANTHROPIC_API_KEY:-}" ]; then
    warn 'ANTHROPIC_API_KEY is set: Claude Code may authenticate with x-api-key, which some upstreams reject (401).'
    dim  'Unset it in your shell profile if you do not need it.'
  fi
  if [ -n "${ANTHROPIC_BASE_URL:-}" ] && [ "${ANTHROPIC_BASE_URL}" != "$BASE_URL" ]; then
    dim "Note: this shell's current ANTHROPIC_BASE_URL ($ANTHROPIC_BASE_URL) differs; the new value applies to new terminals."
  fi

  info ''
  ok 'Setup complete.'
  dim "Open a new terminal (or run: source $rc) and start claude there."
}

# ---------------------------------------------------------------- menu + entry

main() {
  head2 "Claude Code <-> Proxy429 one-click setup  v$SCRIPT_VERSION"

  if [ "$BAKED_ACTION" = 'restore' ]; then
    do_restore
    return 0
  fi

  if [ -z "$BAKED_BASE_URL" ] && [ -f "$MANIFEST" ]; then
    info ''
    info 'Choose an action:'
    info '  1. Write the proxy config (Claude Code keeps its built-in model names)'
    info '  2. Restore the pre-install state (remove the block)'
    info ''
    local choice=''
    read_tty choice 'Enter 1 / 2 [1]: '
    case "$(_trim "$choice")" in
      2) do_restore; return 0 ;;
    esac
  fi

  resolve_window

  if [ -n "$BAKED_BASE_URL" ]; then
    BASE_URL="$BAKED_BASE_URL"
  else
    local ans=''
    read_tty ans "Proxy address [$DEFAULT_BASE_URL]: "
    ans=$(_trim "$ans")
    [ -n "$ans" ] && BASE_URL="$ans"
    [ -n "$BASE_URL" ] || BASE_URL="$DEFAULT_BASE_URL"
  fi
  BASE_URL=$(_trim "$BASE_URL")
  _valid_base "$BASE_URL" || die "Invalid address '$BASE_URL' (expected http(s)://host[:port][/path], no quotes or spaces)."

  do_install
}

main
exit 0
}
