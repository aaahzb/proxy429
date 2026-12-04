<#
Claude Code <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\claude-setup.ps1
  (usually you run the command shown on the web console Claude Code section:
     irm '<proxy-address>/__claudesetup.ps1?...' | iex
   with the address/model baked in for the current config - the install runs
   without prompts; the restore variant asks for confirmation)

Menu (interactive variant without baked parameters, when a backup exists):
  1 = install/update (point Claude Code at this proxy)
  9 = restore the pre-install values

The script persists User-scope environment variables (they apply to new
terminals regardless of shell - cmd, PowerShell, Git Bash):
  ANTHROPIC_BASE_URL   the proxy address (http://127.0.0.1:8080 by default)
  ANTHROPIC_AUTH_TOKEN placeholder "proxy429" (the proxy does not verify the
                       client token; each route's api field injects the real
                       upstream key)
  ANTHROPIC_MODEL      optional default model (a route representative name);
                       left untouched unless a model is chosen

The first install records the pre-install values in
~/.claude/backup-proxy429/manifest.txt; the restore variant puts them back
becoming effective again and removes the backup directory. A value changed by
the user after installation is left untouched during restore (same rule as the
Grok setup script's XAI_API_KEY handling).

Note: if ANTHROPIC_API_KEY is set, Claude Code may authenticate with the
x-api-key header instead; upstreams that only accept Authorization: Bearer
(such as Volcengine ARK) return 401 to that - the script warns and leaves it
alone (remove it yourself if you do not need it).
#>

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '1.0.0'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8080'
$BACKUP_DIRNAME   = 'backup-proxy429'
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); non-empty values skip
# the corresponding prompts, so paste-and-run works. BAKED_MODEL = __restore__
# goes straight to restore; __keep__ leaves ANTHROPIC_MODEL untouched; any
# other value pins that default model name.
$BAKED_BASE_URL = ''
$BAKED_MODEL    = ''

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

$script:Model   = ''   # chosen default model; '' and __keep__ both mean "do not set"
$script:BaseUrl = ''   # asked at install time or baked in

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
    foreach ($k in @('format', 'prev_base_url', 'prev_auth_token', 'prev_model', 'wrote_base_url', 'wrote_auth_token', 'wrote_model')) {
        if (-not $map.ContainsKey($k)) {
            Die "Backup manifest is incomplete (missing '$k'):
  $Manifest
Refusing to continue. To start over, delete that directory and rerun the setup (the current values then count as the pre-install state)."
        }
    }
    if ($map['format'] -ne 'env-v1') {
        Die "Backup manifest has an unknown format '$($map['format'])':
  $Manifest
Refusing to continue; delete that directory and rerun the setup to start over."
    }
    return $map
}

function Write-Manifest {
    param([hashtable]$Map)
    New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
    $order = @('format', 'prev_base_url', 'wrote_base_url', 'prev_auth_token', 'wrote_auth_token', 'prev_model', 'wrote_model')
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
    if ($Value -notmatch '^(?i)https?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?$') { return $false }
    return $true
}

function Test-ModelName {
    param([string]$Value)
    if ($Value -eq '' -or $Value -eq '__keep__' -or $Value -eq '__restore__') { return $true }
    if ($Value.Length -gt 100) { return $false }
    if ($Value -notmatch '^[A-Za-z0-9._*/:+-]+$') { return $false }
    return $true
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
    $modelWrote = $m['wrote_model']
    if ($modelWrote -ne $SKIP_MARK) {
        $pairs += @{ Name = 'ANTHROPIC_MODEL'; Prev = $m['prev_model']; Wrote = $modelWrote }
    }

    Write-Host ''
    Write-Host 'The following User environment variables will be restored:'
    foreach ($p in $pairs) {
        $cur = Get-UserEnv $p.Name
        Write-Dim ("  {0}: current '{1}' -> '{2}'" -f $p.Name, (Show-EnvValue $p.Name $cur), (Show-EnvValue $p.Name $p.Prev))
    }
    Write-Dim 'Then the backup directory is deleted.'
    $ans = Read-Host 'Type y to continue, anything else to cancel'
    if ($ans -notmatch '^(?i)y(es)?$') {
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
        $m = @{}
        $m['prev_base_url']   = Get-UserEnv 'ANTHROPIC_BASE_URL'
        $m['prev_auth_token'] = Get-UserEnv 'ANTHROPIC_AUTH_TOKEN'
        $m['prev_model']      = Get-UserEnv 'ANTHROPIC_MODEL'
    } else {
        # Keep the pre-install values recorded by the first install; only the
        # "wrote" side reflects this run.
        $m = Read-Manifest
    }
    $m['format'] = 'env-v1'
    $m['wrote_base_url'] = $script:BaseUrl
    $m['wrote_auth_token'] = $BEARER_TOKEN
    $keptModel = ''
    if ($script:Model -ne '') {
        $m['wrote_model'] = $script:Model
    } else {
        # When an earlier install pinned a model, that value is still what we
        # wrote; keep the write record so restore can still undo it.
        if ($firstInstall) { $m['wrote_model'] = $SKIP_MARK }
        elseif ($m['wrote_model'] -ne $SKIP_MARK) { $keptModel = $m['wrote_model'] }
    }

    # Manifest first, environment second: the manifest is the only copy of the
    # pre-install values, so a failure before it lands must not touch the env.
    Write-Manifest $m
    Write-Ok "backup manifest written to $Manifest"

    Set-UserEnv 'ANTHROPIC_BASE_URL' $script:BaseUrl
    Set-Item -LiteralPath 'Env:ANTHROPIC_BASE_URL' -Value $script:BaseUrl
    Write-Ok "ANTHROPIC_BASE_URL=$($script:BaseUrl)"
    Set-UserEnv 'ANTHROPIC_AUTH_TOKEN' $BEARER_TOKEN
    Set-Item -LiteralPath 'Env:ANTHROPIC_AUTH_TOKEN' -Value $BEARER_TOKEN
    Write-Ok "ANTHROPIC_AUTH_TOKEN=$BEARER_TOKEN (placeholder; the proxy injects the real key)"

    if ($script:Model -ne '') {
        Set-UserEnv 'ANTHROPIC_MODEL' $script:Model
        Set-Item -LiteralPath 'Env:ANTHROPIC_MODEL' -Value $script:Model
        Write-Ok "ANTHROPIC_MODEL=$($script:Model)"
    } elseif ($keptModel -ne '') {
        Write-Dim "ANTHROPIC_MODEL left at the previously written value '$keptModel'"
    } else {
        Write-Dim 'ANTHROPIC_MODEL left untouched (Claude Code keeps its own model choice)'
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

    if ($BAKED_MODEL -eq '__restore__') {
        Invoke-Proxy429Restore
        return
    }

    if ($BAKED_MODEL -eq '' -and (Test-Path -LiteralPath $Manifest)) {
        Write-Host ''
        Write-Host 'Choose an action:'
        Write-Host '  1. Install/update (point Claude Code at this proxy)'
        Write-Host '  9. Restore the pre-install state (remove the variables)'
        Write-Host ''
        $choice = Read-Host 'Enter 1 / 9 [1]'
        if ($choice -eq '9') {
            Invoke-Proxy429Restore
            return
        }
    }

    $ans = ''
    if ($BAKED_BASE_URL -ne '') {
        $script:BaseUrl = $BAKED_BASE_URL
    } else {
        $ans = Read-Host "Proxy address [$DEFAULT_BASE_URL]"
        if ($ans -ne '') { $script:BaseUrl = $ans.Trim() } else { $script:BaseUrl = $DEFAULT_BASE_URL }
    }
    if (-not (Test-BaseUrl $script:BaseUrl)) {
        Die "Invalid address '$($script:BaseUrl)' (expected http(s)://host[:port][/path], no quotes or spaces)."
    }

    if ($BAKED_MODEL -ne '') {
        $script:Model = $BAKED_MODEL
        if ($script:Model -eq '__keep__') { $script:Model = '' }
    } else {
        $ans = Read-Host 'Default model name (empty = leave ANTHROPIC_MODEL untouched)'
        $script:Model = $ans.Trim()
        if ($script:Model -eq '__keep__') { $script:Model = '' }
    }
    if (-not (Test-ModelName $script:Model)) {
        Die "Invalid model name '$($script:Model)' (allowed: letters, digits, . _ * / : + -, at most 100)."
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
