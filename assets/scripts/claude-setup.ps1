<#
Claude Code <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\claude-setup.ps1
  (usually you run the command shown on the web console Claude Code section:
     irm '<proxy-address>/__claudesetup.ps1?...' | iex
   with the address and the context-window settings baked in for the current
   config - the install runs without prompts; the restore variant asks for
   confirmation)

The script has exactly two actions:
  1. Write the proxy config (Claude Code keeps its own built-in model names)
  2. Restore the pre-install state

The script persists User-scope environment variables (they apply to new
terminals regardless of shell - cmd, PowerShell, Git Bash):
  ANTHROPIC_BASE_URL   the proxy address (http://127.0.0.1:8080 by default)
  ANTHROPIC_AUTH_TOKEN placeholder "proxy429" (the proxy does not verify the
                       client token; each route's api field injects the real
                       upstream key)
  CLAUDE_CODE_AUTO_COMPACT_WINDOW
                       floor(context window * compact percent / 100); the
                       console sends the context window (default 262144) and
                       the compact threshold (default 95%)

ANTHROPIC_MODEL is never written or modified: the console has no default-model
choice any more, Claude Code keeps choosing its own built-in model names. If
ANTHROPIC_MODEL is already set, the script prints a warning and leaves it alone.

The first install records the pre-install values in
~/.claude/backup-proxy429/manifest.txt (format env-v2); the restore variant
puts them back and removes the backup directory. A value changed by the user
after installation is left untouched during restore (same rule as the Grok
setup script's XAI_API_KEY handling). Manifests written by the previous
env-v1 script are still restored; installing over one reverts the model pin
that old script may have written.

Note: if ANTHROPIC_API_KEY is set, Claude Code may authenticate with the
x-api-key header instead; upstreams that only accept Authorization: Bearer
(such as Volcengine ARK) return 401 to that - the script warns and leaves it
alone (remove it yourself if you do not need it).
#>

# ============================================================================
# FORBIDDEN - HARD USER RULE / 硬性规则
# 严禁把模型名字显式写到编程工具的配置里
# NEVER write any model name explicitly into a coding tool's configuration.
# The coding tool must keep its OWN built-in model names. This script may only
# configure connectivity (base_url / token / context window). Writing a model
# name, a default model, a model pin or a model list here is a regression - do
# not do it, ever.
# ============================================================================

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '2.0.0'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8080'
$BACKUP_DIRNAME   = 'backup-proxy429'
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it
$DEFAULT_CTX      = 262144
$DEFAULT_COMPACT  = 95

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); non-empty values skip
# the corresponding prompts, so paste-and-run works. BAKED_ACTION = restore
# goes straight to restore; otherwise the install runs non-interactively when
# the address is baked.
$BAKED_BASE_URL = ''
$BAKED_CONTEXT_WINDOW = ''
$BAKED_COMPACT_PERCENT = ''
$BAKED_ACTION = ''

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

$script:BaseUrl          = ''   # asked at install time or baked in
$script:AutoCompactWindow = 0   # floor(ctx * compact / 100), written to the env

# ---------------------------------------------------------------- output helpers

function Write-Ok    { param($m) Write-Host "[OK] " -ForegroundColor Green -NoNewline; Write-Host $m }
function Write-Warn2 { param($m) Write-Host "[!]  " -ForegroundColor Yellow -NoNewline; Write-Host $m }
function Write-Head  { param($m) Write-Host ''; Write-Host $m -ForegroundColor White }
function Write-Dim   { param($m) Write-Host $m -ForegroundColor DarkGray }
function Die {
    param($m)
    Write-Host ''
    Write-Host "[X] $m" -ForegroundColor Red
    throw $ABORT_SENTINEL
}

# ---------------------------------------------------------------- paths

$ClaudeHomeDir = if ($env:CLAUDE_CONFIG_DIR) { $env:CLAUDE_CONFIG_DIR } else { Join-Path $HOME '.claude' }
$BackupDir     = Join-Path $ClaudeHomeDir $BACKUP_DIRNAME
$Manifest      = Join-Path $BackupDir 'manifest.txt'

$UNSET_MARK = '__UNSET__'
$SKIP_MARK  = '__SKIPPED__'

# ---------------------------------------------------------------- manifest

function Read-Manifest {
    $map = @{}
    foreach ($line in (Get-Content -LiteralPath $Manifest -Encoding UTF8)) {
        $eq = $line.IndexOf('=')
        if ($eq -le 0) { continue }
        $map[$line.Substring(0, $eq)] = $line.Substring($eq + 1)
    }
    # The manifest is the only record of the pre-install values; acting on a
    # truncated/foreign one would restore $null over a live variable.
    if (-not $map.ContainsKey('format')) {
        Die "Backup manifest is incomplete (missing 'format'):
  $Manifest
Refusing to continue. To start over, delete that directory and rerun the setup (the current values then count as the pre-install state)."
    }
    if ($map['format'] -eq 'env-v2') {
        $required = @('prev_base_url', 'wrote_base_url', 'prev_auth_token', 'wrote_auth_token', 'prev_auto_compact_window', 'wrote_auto_compact_window')
    } elseif ($map['format'] -eq 'env-v1') {
        $required = @('prev_base_url', 'wrote_base_url', 'prev_auth_token', 'wrote_auth_token', 'prev_model', 'wrote_model')
    } else {
        Die "Backup manifest has an unknown format '$($map['format'])':
  $Manifest
Refusing to continue; delete that directory and rerun the setup to start over."
    }
    foreach ($k in $required) {
        if (-not $map.ContainsKey($k)) {
            Die "Backup manifest is incomplete (missing '$k'):
  $Manifest
Refusing to continue. To start over, delete that directory and rerun the setup (the current values then count as the pre-install state)."
        }
    }
    return $map
}

function Write-Manifest {
    param([hashtable]$Map)
    New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
    $order = @('format', 'prev_base_url', 'wrote_base_url', 'prev_auth_token', 'wrote_auth_token', 'prev_auto_compact_window', 'wrote_auto_compact_window')
    $lines = foreach ($k in $order) { "$k=$($Map[$k])" }
    $content = ($lines -join "`n") + "`n"
    $tmp = "$Manifest.tmp.$PID"
    [System.IO.File]::WriteAllText($tmp, $content, (New-Object System.Text.UTF8Encoding($false)))
    Move-Item -LiteralPath $tmp -Destination $Manifest -Force
    $readback = [System.IO.File]::ReadAllText($Manifest)
    if ($readback -ne $content) {
        Die "manifest readback mismatch at $Manifest (a sync client may be interfering with files in this directory); no environment variables were changed."
    }
}

function Get-UserEnv {
    param([string]$Name)
    $v = [Environment]::GetEnvironmentVariable($Name, 'User')
    if ($null -eq $v -or $v -eq '') { return $UNSET_MARK }
    return $v
}

function Set-UserEnv {
    param([string]$Name, [string]$Value)
    [Environment]::SetEnvironmentVariable($Name, $Value, 'User')
    $readback = [Environment]::GetEnvironmentVariable($Name, 'User')
    if ($readback -ne $Value) {
        Die "environment variable readback mismatch for $Name (expected '$Value', got '$readback')."
    }
}

# Values echoed to the terminal: ANTHROPIC_AUTH_TOKEN may hold a real API key
# (routes without api need one), so never print it.
function Show-EnvValue {
    param([string]$Name, [string]$Value)
    if ($Value -eq $UNSET_MARK) { return '(unset)' }
    if ($Name -eq 'ANTHROPIC_AUTH_TOKEN') { return '(hidden)' }
    return $Value
}

# ---------------------------------------------------------------- validation

function Test-BaseUrl {
    param([string]$Value)
    if ($null -eq $Value) { return $false }
    if ($Value -notmatch '(?i)\Ahttps?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?\z') { return $false }
    return $true
}

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
function Test-IntRange {
    param([string]$Value, [long]$Min, [long]$Max)
    if ($Value -notmatch '^[0-9]{1,7}\z') { return $false }
    $n = [long]$Value
    if ($n -lt $Min) { return $false }
    if ($n -gt $Max) { return $false }
    return $true
}

function Resolve-WindowSettings {
    $ctx = [long]$DEFAULT_CTX
    $compact = [long]$DEFAULT_COMPACT
    if ($BAKED_CONTEXT_WINDOW -ne '') {
        if (-not (Test-IntRange $BAKED_CONTEXT_WINDOW 4096 2000000)) {
            Die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
        }
        $ctx = [long]$BAKED_CONTEXT_WINDOW
    }
    if ($BAKED_COMPACT_PERCENT -ne '') {
        if (-not (Test-IntRange $BAKED_COMPACT_PERCENT 1 99)) {
            Die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
        }
        $compact = [long]$BAKED_COMPACT_PERCENT
    }
    return @{ Ctx = $ctx; Compact = $compact; Window = [long][math]::Floor([double]$ctx * [double]$compact / 100.0) }
}

# ---------------------------------------------------------------- restore

function Invoke-Proxy429Restore {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'

    Write-Head 'Restore: put back the pre-install Claude Code environment variables'
    if (-not (Test-Path -LiteralPath $Manifest)) {
        Die "Backup manifest not found:
  $Manifest
Nothing to restore - this script was probably never run, or was already restored."
    }
    $m = Read-Manifest

    $pairs = @(
        @{ Name = 'ANTHROPIC_BASE_URL';   Prev = $m['prev_base_url'];   Wrote = $m['wrote_base_url'] },
        @{ Name = 'ANTHROPIC_AUTH_TOKEN'; Prev = $m['prev_auth_token']; Wrote = $m['wrote_auth_token'] }
    )
    if ($m['format'] -eq 'env-v2') {
        $pairs += @{ Name = 'CLAUDE_CODE_AUTO_COMPACT_WINDOW'; Prev = $m['prev_auto_compact_window']; Wrote = $m['wrote_auto_compact_window'] }
    } else {
        # Legacy env-v1 manifest: the old script could pin ANTHROPIC_MODEL.
        $modelWrote = $m['wrote_model']
        if ($modelWrote -ne $SKIP_MARK) {
            $pairs += @{ Name = 'ANTHROPIC_MODEL'; Prev = $m['prev_model']; Wrote = $modelWrote }
        }
    }

    Write-Host ''
    Write-Host 'The following User environment variables will be restored:'
    foreach ($p in $pairs) {
        $cur = Get-UserEnv $p.Name
        Write-Dim ("  {0}: current '{1}' -> '{2}'" -f $p.Name, (Show-EnvValue $p.Name $cur), (Show-EnvValue $p.Name $p.Prev))
    }
    Write-Dim 'Then the backup directory is deleted.'
    $ans = Read-Host 'Type y to continue, anything else to cancel'
    if (("$ans").Trim() -notmatch '^(?i)y(es)?$') {
        Write-Host 'Cancelled; no environment variables were changed.'
        return
    }

    foreach ($p in $pairs) {
        $cur = Get-UserEnv $p.Name
        if ($cur -ne $p.Wrote) {
            Write-Warn2 ("{0} is no longer the value the setup wrote; left untouched." -f $p.Name)
            continue
        }
        if ($p.Prev -eq $UNSET_MARK) {
            [Environment]::SetEnvironmentVariable($p.Name, $null, 'User')
            Remove-Item -LiteralPath "Env:$($p.Name)" -ErrorAction SilentlyContinue
            Write-Ok "$($p.Name) removed"
        } else {
            Set-UserEnv $p.Name $p.Prev
            Set-Item -LiteralPath "Env:$($p.Name)" -Value $p.Prev
            if ($p.Name -eq 'ANTHROPIC_AUTH_TOKEN') {
                Write-Ok "$($p.Name) restored"
            } else {
                Write-Ok "$($p.Name) restored to '$($p.Prev)'"
            }
        }
    }

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; new terminals no longer point Claude Code at the proxy.'
    Write-Dim 'Open a new terminal for the change to take effect.'
}

# ---------------------------------------------------------------- install / update

function Invoke-Proxy429Install {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'

    $firstInstall = -not (Test-Path -LiteralPath $Manifest)
    if ($firstInstall) {
        $m = $null
    } else {
        $m = Read-Manifest
    }

    # Installing over an env-v1 manifest: that script may have pinned
    # ANTHROPIC_MODEL. This version never manages the model, so put the model
    # back exactly when it still holds the value the old script wrote.
    if ($null -ne $m -and $m['format'] -eq 'env-v1') {
        $oldModel = $m['wrote_model']
        if ($oldModel -ne $SKIP_MARK -and $oldModel -ne '') {
            if ((Get-UserEnv 'ANTHROPIC_MODEL') -eq $oldModel) {
                if ($m['prev_model'] -eq $UNSET_MARK) {
                    [Environment]::SetEnvironmentVariable('ANTHROPIC_MODEL', $null, 'User')
                    Remove-Item -LiteralPath 'Env:ANTHROPIC_MODEL' -ErrorAction SilentlyContinue
                    Write-Ok 'reverted ANTHROPIC_MODEL pinned by the previous setup (removed)'
                } else {
                    Set-UserEnv 'ANTHROPIC_MODEL' $m['prev_model']
                    Set-Item -LiteralPath 'Env:ANTHROPIC_MODEL' -Value $m['prev_model']
                    Write-Ok "reverted ANTHROPIC_MODEL pinned by the previous setup to '$($m['prev_model'])'"
                }
            } else {
                Write-Dim 'ANTHROPIC_MODEL is no longer the value the previous setup wrote; left untouched.'
            }
        }
    }

    # Build the env-v2 manifest. The "prev" side always comes from the first
    # install (or the legacy manifest); it never records our own wrote values.
    $nm = @{}
    $nm['format'] = 'env-v2'
    if ($null -eq $m) {
        $nm['prev_base_url']            = Get-UserEnv 'ANTHROPIC_BASE_URL'
        $nm['prev_auth_token']          = Get-UserEnv 'ANTHROPIC_AUTH_TOKEN'
        $nm['prev_auto_compact_window'] = Get-UserEnv 'CLAUDE_CODE_AUTO_COMPACT_WINDOW'
    } else {
        $nm['prev_base_url']   = $m['prev_base_url']
        $nm['prev_auth_token'] = $m['prev_auth_token']
        if ($m['format'] -eq 'env-v2') {
            $nm['prev_auto_compact_window'] = $m['prev_auto_compact_window']
        } else {
            $nm['prev_auto_compact_window'] = Get-UserEnv 'CLAUDE_CODE_AUTO_COMPACT_WINDOW'
        }
    }
    $nm['wrote_base_url']            = $script:BaseUrl
    $nm['wrote_auth_token']          = $BEARER_TOKEN
    $nm['wrote_auto_compact_window'] = "$($script:AutoCompactWindow)"

    # Manifest first, environment second: the manifest is the only copy of the
    # pre-install values, so a failure before it lands must not touch the env.
    Write-Manifest $nm
    Write-Ok "backup manifest written to $Manifest"

    Set-UserEnv 'ANTHROPIC_BASE_URL' $script:BaseUrl
    Set-Item -LiteralPath 'Env:ANTHROPIC_BASE_URL' -Value $script:BaseUrl
    Write-Ok "ANTHROPIC_BASE_URL=$($script:BaseUrl)"
    Set-UserEnv 'ANTHROPIC_AUTH_TOKEN' $BEARER_TOKEN
    Set-Item -LiteralPath 'Env:ANTHROPIC_AUTH_TOKEN' -Value $BEARER_TOKEN
    Write-Ok "ANTHROPIC_AUTH_TOKEN=$BEARER_TOKEN (placeholder; the proxy injects the real key)"
    Set-UserEnv 'CLAUDE_CODE_AUTO_COMPACT_WINDOW' "$($script:AutoCompactWindow)"
    Set-Item -LiteralPath 'Env:CLAUDE_CODE_AUTO_COMPACT_WINDOW' -Value "$($script:AutoCompactWindow)"
    Write-Ok "CLAUDE_CODE_AUTO_COMPACT_WINDOW=$($script:AutoCompactWindow)"

    $userModel = [Environment]::GetEnvironmentVariable('ANTHROPIC_MODEL', 'User')
    if ($null -ne $userModel -and $userModel -ne '') {
        Write-Warn2 "ANTHROPIC_MODEL is set ('$userModel'): Claude Code will use that model name instead of its built-in default; this script leaves it untouched."
    }

    foreach ($scope in @('User', 'Machine', 'Process')) {
        $v = [Environment]::GetEnvironmentVariable('ANTHROPIC_API_KEY', $scope)
        if ($null -ne $v -and $v -ne '') {
            Write-Warn2 "ANTHROPIC_API_KEY is set ($scope scope): Claude Code may authenticate with x-api-key, which some upstreams reject (401)."
            Write-Dim 'Remove it yourself if you do not need it.'
            break
        }
    }

    Write-Host ''
    Write-Ok 'Setup complete.'
    Write-Dim 'Open a NEW terminal (open ones keep their old environment) and start claude there.'
}

# ---------------------------------------------------------------- menu + entry

function Invoke-Proxy429Main {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = 'Stop'

    Write-Head "Claude Code <-> Proxy429 one-click setup  v$SCRIPT_VERSION"

    if ($BAKED_ACTION -eq 'restore') {
        Invoke-Proxy429Restore
        return
    }

    if ($BAKED_BASE_URL -eq '' -and (Test-Path -LiteralPath $Manifest)) {
        Write-Host ''
        Write-Host 'Choose an action:'
        Write-Host '  1. Write the proxy config (Claude Code keeps its built-in model names)'
        Write-Host '  2. Restore the pre-install state (remove the variables)'
        Write-Host ''
        $choice = Read-Host 'Enter 1 / 2 [1]'
        if (("$choice").Trim() -eq '2') {
            Invoke-Proxy429Restore
            return
        }
    }

    $window = Resolve-WindowSettings
    $script:AutoCompactWindow = $window.Window
    Write-Dim ("Context window {0}, compact at {1}% -> CLAUDE_CODE_AUTO_COMPACT_WINDOW={2}" -f $window.Ctx, $window.Compact, $window.Window)

    if ($BAKED_BASE_URL -ne '') {
        $script:BaseUrl = $BAKED_BASE_URL
    } else {
        $ans = Read-Host "Proxy address [$DEFAULT_BASE_URL]"
        $ans = ("$ans").Trim()
        if ($ans -ne '') { $script:BaseUrl = $ans } else { $script:BaseUrl = $DEFAULT_BASE_URL }
    }
    $script:BaseUrl = $script:BaseUrl.Trim()
    if (-not (Test-BaseUrl $script:BaseUrl)) {
        Die "Invalid address '$($script:BaseUrl)' (expected http(s)://host[:port][/path], no quotes or spaces)."
    }

    Invoke-Proxy429Install
}

try {
    Invoke-Proxy429Main
} catch {
    if ("$_" -ne $ABORT_SENTINEL) { throw }
    # Under iex, exit would close the caller's console window; return instead.
    if ($PSCommandPath) { exit 1 }
}
