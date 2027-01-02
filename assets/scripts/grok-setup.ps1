<#
Grok Build <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\grok-setup.ps1
  (usually you run the command shown on the web console Grok section:
     irm '<proxy-address>/__groksetup.ps1?...' | iex
   with the address baked in for the current config - the install runs
   without prompts; the restore variant asks for confirmation)

Menu (interactive variant without baked parameters):
  1 = write the proxy config (asks for the address)
  2 = restore the pre-install backup (discards edits made after installation)

Structure follows the Codex one-click script: backup/restore + surgical
config.toml rewrite (section-aware line scanner) + atomic write. The proxy does
not verify the client token (each route's api field injects the real upstream
key), so no key prompt exists here.

The install writes addresses and context-window settings, never a default
model name:

  [endpoints] xai_api_base_url      public-API base: both the chat lane and Grok's
                                    built-in web-search sub-client follow it, so
                                    every model config (built-in ids like
                                    <model-id> and ids a future Grok Build release
                                    adds) stays on the proxy with no re-run
  [features]  remote_fetch = false  disable the startup model-list fetch: the
                                    client keeps its own built-in catalog (the
                                    /model picker shows Grok's native ids, which
                                    grow with client upgrades), and the proxy
                                    routes those native names via the routes
                                    patterns
  [session]   auto_compact_threshold_percent
                                    compact at this percentage of a model's
                                    context window (default 95)
  [model."<id>"] context_window     the window size declared for every model id
                                    `grok models` currently lists (default
                                    500000). Grok only compacts inside the
                                    window it believes a model has; the ids are
                                    read from a throwaway GROK_HOME so the call
                                    stays offline. Re-run this install after
                                    upgrading Grok so new built-in models also
                                    get the window. When the enumeration fails
                                    the script warns and skips only these
                                    per-model writes.

Any [endpoints] models_base_url (including one left behind by earlier versions
of this script, or one written by hand) is removed: its mere presence makes
Grok skip its built-in model catalog (field test with Grok Build 1.0.100 - with
the key the picker lists no models at all; without it the picker shows
<model-id> (default) + <model-id-b> while the chat lane still follows
xai_api_base_url).

Model entries written by earlier versions of this script ([model.<id>] sections,
[models] default/web_search) are removed on the first run of this version; a
default/web_search value the pre-install backup also had is restored instead.
[models] default_reasoning_effort is left untouched (an effort level, not a
model name; Grok keeps sending/displaying effort with it).

With the web console's "cache-friendly" option baked in (BAKED_CACHE_FRIENDLY=1),
the script also rewrites [compaction.pruning] retained = "after_request" in
place when the table exists and appends the table otherwise. That setting stops
requests below half the context window from replacing old tool results, so
their cached prompt prefix survives across turns. Baking 0 (the console's box
unchecked) does the reverse: the retained this script writes is removed, and
the table is dropped when nothing else is left in it - a retained value of the
user's own, other keys and comments keep the table. With no baked value at all
(a link from an older console) the table is left untouched. A config that
already defines compaction.pruning implicitly (a top-level dotted key naming
the table itself, or an inline table) cannot take an explicit table header; the
script warns and skips that one edit instead of writing invalid TOML.

Auto-review prompt type ([auto_mode] prompt_type, independent of cache-friendly):
On every install - with cache-friendly on, off, or unset - the script writes
[auto_mode] prompt_type = "bare_instructions" into config.toml (an existing
prompt_type key is rewritten in place; an existing [auto_mode] table without
it gains the key; sibling keys such as enabled are left untouched). Grok's
default review prompt (full) appends the whole recent conversation and past
permission decisions to every permission-check request, which can grow to
hundreds of thousands of tokens and trip Grok's local context-window check;
bare_instructions sends only Grok's review rules (plus any custom review
prompt) and the proposed action, so review requests stay small. AGENTS.md
project instructions and past decisions are not sent in this mode either, so
a destructive command justified only by an earlier user message is more
likely to ask you instead of being auto-allowed (a review failure also falls
back to asking). Because prompt_type lives in config.toml, restore undoes it
together with the config.toml backup restore. Earlier 2.3.0 script versions
wrote the User environment variable GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE
instead; Grok's launcher overrides that variable from config.toml, so this
version no longer writes it on install. Restore still cleans up a User
environment value recorded by an older version's auto-review-prompt-type
marker when the current value is unchanged. Fully quit Grok and its
background service, then start Grok again for this to take effect
(prompt_type applies when Grok's background review service starts).
#>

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

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '2.4.0'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'
$DEFAULT_CTX      = 500000
$DEFAULT_COMPACT  = 95
$BACKUP_DIRNAME   = 'backup-proxy429'
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it
$AUTO_PROMPT_TYPE = 'bare_instructions'

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); a non-empty base or
# action skips the menu, so paste-and-run works. The console sends the same
# shared context-window / compact-threshold values to every client script;
# standalone runs fall back to Grok's larger default window (500000) and 95%.
$BAKED_BASE_URL = ''
$BAKED_CONTEXT_WINDOW = ''
$BAKED_COMPACT_PERCENT = ''
$BAKED_CACHE_FRIENDLY = ''
$BAKED_ACTION = ''

$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')
# cache=0 (the console's checkbox was unchecked): remove the retained this script writes, and drop
# the table when nothing else is left in it. An empty anchor (a link baked by an older console that
# never carried the parameter) still leaves the whole table untouched.
$CacheOff = ($BAKED_CACHE_FRIENDLY -eq '0')

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

$script:BaseUrl = ''   # asked at install time or baked in
$script:CtxWindow = 0  # resolved from BAKED_CONTEXT_WINDOW or DEFAULT_CTX
$script:CompactPercent = 0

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

function Test-SameBytes {
    param([string]$A, [string]$B)
    $ba = [System.IO.File]::ReadAllBytes($A)
    $bb = [System.IO.File]::ReadAllBytes($B)
    if ($ba.Length -ne $bb.Length) { return $false }
    for ($i = 0; $i -lt $ba.Length; $i++) { if ($ba[$i] -ne $bb[$i]) { return $false } }
    return $true
}

function Test-BaseUrl {
    param([string]$Value)
    if ($null -eq $Value) { return $false }
    if ($Value -notmatch '(?i)\Ahttps?://[A-Za-z0-9.:\[\]-]+(/[A-Za-z0-9._~/-]*)?\z') { return $false }
    return $true
}

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
function Resolve-WindowSettings {
    $ctx = [long]$DEFAULT_CTX
    $pct = [long]$DEFAULT_COMPACT
    if ($BAKED_CONTEXT_WINDOW -ne '') {
        if ($BAKED_CONTEXT_WINDOW -notmatch '^[0-9]{1,7}\z') {
            Die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
        }
        $ctx = [long]$BAKED_CONTEXT_WINDOW
        if ($ctx -lt 4096 -or $ctx -gt 2000000) {
            Die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
        }
    }
    if ($BAKED_COMPACT_PERCENT -ne '') {
        if ($BAKED_COMPACT_PERCENT -notmatch '^[0-9]{1,7}\z') {
            Die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
        }
        $pct = [long]$BAKED_COMPACT_PERCENT
        if ($pct -lt 1 -or $pct -gt 99) {
            Die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
        }
    }
    $script:CtxWindow = $ctx
    $script:CompactPercent = $pct
}

# Enumerate the model ids Grok Build's built-in catalog currently lists. A
# throwaway GROK_HOME with remote_fetch off and a dummy key keeps the call
# offline and independent of the user's config; the ids come from the
# human-readable "grok models" output ("  * <model-id> (default)", "  - <model-id-b>").
# Returns $null when grok is missing, exits non-zero, or lists nothing - the
# caller warns and skips only the per-model context_window writes.
function Get-BuiltinModelIds {
    $exe = Get-Command grok -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $exe) { return $null }
    $tmpHome = Join-Path ([System.IO.Path]::GetTempPath()) ("proxy429-grok-home-" + $PID)
    $oldHome = $env:GROK_HOME
    $oldKey = $env:XAI_API_KEY
    $ids = $null
    try {
        New-Item -ItemType Directory -Force -Path $tmpHome | Out-Null
        $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText((Join-Path $tmpHome 'config.toml'), "[features]`nremote_fetch = false`n", $utf8NoBom)
        $env:GROK_HOME = $tmpHome
        $env:XAI_API_KEY = 'proxy429'
        $prevEap = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'Continue'
            $out = & $exe.Source models 2>$null
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($LASTEXITCODE -eq 0) {
            $text = (($out | Out-String) -replace "`e\[[0-9;]*m", '')
            $list = New-Object System.Collections.Generic.List[string]
            foreach ($raw in ($text -split "`n")) {
                $line = $raw.Trim(" `t`r".ToCharArray())
                if ($line -match '^[*-][ \t]+([A-Za-z0-9._-]+)([ \t]|$)') {
                    if (-not $list.Contains($Matches[1])) { $list.Add($Matches[1]) }
                }
            }
            if ($list.Count -gt 0) { $ids = $list.ToArray() }
        }
    } catch {
        $ids = $null
    } finally {
        if ($null -eq $oldHome) { Remove-Item Env:GROK_HOME -ErrorAction SilentlyContinue } else { $env:GROK_HOME = $oldHome }
        if ($null -eq $oldKey) { Remove-Item Env:XAI_API_KEY -ErrorAction SilentlyContinue } else { $env:XAI_API_KEY = $oldKey }
        Remove-Item -LiteralPath $tmpHome -Recurse -Force -ErrorAction SilentlyContinue
    }
    return $ids
}

# ---------------------------------------------------------------- paths

$GrokHomeDir = if ($env:GROK_HOME) { $env:GROK_HOME } else { Join-Path $HOME '.grok' }
$ConfigPath  = Join-Path $GrokHomeDir 'config.toml'
$BackupDir   = Join-Path $GrokHomeDir $BACKUP_DIRNAME
$BackupConfig = Join-Path $BackupDir 'config.toml'
$Manifest    = Join-Path $BackupDir 'manifest.txt'
$PromptTypeMarker = Join-Path $BackupDir 'auto-review-prompt-type'

# ---------------------------------------------------------------- TOML scanner

# Track bracket depth and multi-line string state to recognize real section headers
$script:Depth = 0
$script:MlState = ''

function Update-ScanState {
    param([string]$Line)
    $n = $Line.Length
    $i = 0
    $instr = ''
    while ($i -lt $n) {
        $c = $Line[$i]
        $c3 = if ($i + 3 -le $n) { $Line.Substring($i, 3) } else { '' }

        if ($script:MlState) {
            if ($script:MlState -eq 'basic' -and $c3 -eq '"""') { $script:MlState = ''; $i += 3; continue }
            if ($script:MlState -eq 'literal' -and $c3 -eq "'''") { $script:MlState = ''; $i += 3; continue }
            if ($script:MlState -eq 'basic' -and $c -eq '\') { $i += 2; continue }
            $i++; continue
        }
        if ($instr) {
            if ($instr -eq 'basic') {
                if ($c -eq '\') { $i += 2; continue }
                if ($c -eq '"') { $instr = '' }
            } else {
                if ($c -eq "'") { $instr = '' }
            }
            $i++; continue
        }
        if ($c3 -eq '"""') { $script:MlState = 'basic';   $i += 3; continue }
        if ($c3 -eq "'''") { $script:MlState = 'literal'; $i += 3; continue }

        switch ($c) {
            '#' { return }
            '"' { $instr = 'basic' }
            "'" { $instr = 'literal' }
            '[' { $script:Depth++ }
            ']' { if ($script:Depth -gt 0) { $script:Depth-- } }
        }
        $i++
    }
}

function Get-TomlKey {
    param([string]$Line)
    $l = $Line.Trim()
    if ($l -eq '' -or $l.StartsWith('#')) { return '' }
    $eq = $l.IndexOf('=')
    if ($eq -lt 1) { return '' }
    $k = $l.Substring(0, $eq).Trim()
    return $k.Trim('"').Trim("'")
}

function Get-TomlValue {
    param([string]$Line)
    $l = $Line.Trim()
    $eq = $l.IndexOf('=')
    if ($eq -lt 0) { return '' }
    return $l.Substring($eq + 1).Trim()
}

# String content of a TOML value for membership checks: quoted values return the
# inner text (a trailing comment after the closing quote does not defeat the
# comparison), anything else is returned trimmed as-is.
function Get-TomlStringVal {
    param([string]$v)
    $v = $v.Trim()
    if ($v.StartsWith('"')) {
        $j = $v.IndexOf('"', 1)
        if ($j -gt 0) { return $v.Substring(1, $j - 1) }
    }
    if ($v.StartsWith("'")) {
        $j = $v.IndexOf("'", 1)
        if ($j -gt 0) { return $v.Substring(1, $j - 1) }
    }
    return $v
}

# Full dotted key path of an assignment line, quotes and whitespace removed
# ("compaction" . pruning = ... normalizes to compaction.pruning); TOML bare
# keys cannot contain these characters, so real key names are unaffected.
function Get-TomlKeyPath {
    param([string]$Line)
    $l = $Line.Trim()
    $eq = $l.IndexOf('=')
    if ($eq -ge 0) { $l = $l.Substring(0, $eq) }
    return ($l -replace '[\s"'']', '')
}

function Format-Val {
    param([string]$v)
    if ($v.Length -gt 58) { return $v.Substring(0, 58) + '...' }
    return $v
}

# ---------------------------------------------------------------- managed sections

function Read-ManagedFromManifest {
    if (-not (Test-Path -LiteralPath $Manifest)) { return @() }
    $ids = @()
    foreach ($line in (Get-Content -LiteralPath $Manifest -Encoding UTF8)) {
        if ($line -match '^managed_models=(.*)$') {
            foreach ($id in ($Matches[1] -split ',')) {
                $id = $id.Trim()
                if ($id -ne '') { $ids += $id }
            }
        }
    }
    return $ids
}

# [models] default/web_search values from the pre-install backup: when this
# script's earlier version overwrote them with a managed model id, the original
# values come back instead of the keys simply disappearing. A value that spans
# multiple lines (a multi-line string or array) is not captured: the restore
# writer handles one-line values only, and writing back a truncated fragment
# would corrupt the config, so such a key is treated as if the backup had none.
function Read-BackupModelsKeys {
    $vals = @{}
    if (-not (Test-Path -LiteralPath $BackupConfig)) { return $vals }
    $raw = Get-Content -LiteralPath $BackupConfig -Raw -Encoding UTF8
    if ($null -eq $raw) { return $vals }
    $raw = $raw -replace "`r`n", "`n"
    $raw = $raw.TrimEnd("`n")
    if ($raw -eq '') { return $vals }
    $script:Depth = 0
    $script:MlState = ''
    $inModels = $false
    foreach ($line in ($raw -split "`n")) {
        $trimmed = $line.Trim()
        $isHeader = (-not $script:MlState) -and ($script:Depth -eq 0) -and $trimmed.StartsWith('[')
        if ($isHeader) {
            $rawHdr = $trimmed
            $close = $rawHdr.IndexOf(']')
            if ($close -gt 0) { $rawHdr = $rawHdr.Substring(0, $close + 1) }
            $rawHdr = $rawHdr.TrimStart('[').TrimEnd(']').Trim()
            $hdr = ($rawHdr.Replace('"','').Replace("'",'') -replace '\s','')
            $inModels = ($hdr -ceq 'models')
            Update-ScanState $line
            continue
        }
        $captureKey = ''
        if ($inModels -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if (($k -ceq 'default' -or $k -ceq 'web_search') -and -not $vals.ContainsKey($k)) {
                $vals[$k] = Get-TomlValue $trimmed
                $captureKey = $k
            }
        }
        Update-ScanState $line
        # The capture line opened a multi-line string/array: the one-line value would be a
        # dangling fragment, so drop it (the restore path then removes the managed value).
        if ($captureKey -ne '' -and ($script:MlState -ne '' -or $script:Depth -ne 0)) {
            $vals.Remove($captureKey)
        }
    }
    return $vals
}

# ---------------------------------------------------------------- legacy prompt-type env cleanup

# Legacy cleanup for backups made by script version 2.3.0, which persisted
# GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE in the User environment instead of
# config.toml. When auto-review-prompt-type is present, restores the recorded
# pre-install User value (or removes the variable) only while the current User
# value is still bare_instructions. A value the user changed is left alone.
function Restore-AutoReviewPromptType {
    if (-not (Test-Path -LiteralPath $PromptTypeMarker)) { return }
    $hadPrev = '0'
    $prevVal = ''
    foreach ($line in (Get-Content -LiteralPath $PromptTypeMarker -Encoding UTF8)) {
        if ($line -like 'had_previous=*') { $hadPrev = $line.Substring('had_previous='.Length) }
        elseif ($line -like 'previous=*') { $prevVal = $line.Substring('previous='.Length) }
    }
    $current = [Environment]::GetEnvironmentVariable('GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE', 'User')
    if ($current -ne $AUTO_PROMPT_TYPE) {
        if ($null -ne $current -and $current -ne '') {
            Write-Dim 'GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) changed since installation; left in place'
        } else {
            Write-Dim 'GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) already unset; nothing to restore'
        }
        return
    }
    if ($hadPrev -eq '1' -and $prevVal -ne '') {
        [Environment]::SetEnvironmentVariable('GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE', $prevVal, 'User')
        $env:GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE = $prevVal
        Write-Ok "GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) restored to its pre-install value '$prevVal'"
    } else {
        [Environment]::SetEnvironmentVariable('GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE', $null, 'User')
        if ($env:GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE -eq $AUTO_PROMPT_TYPE) {
            Remove-Item Env:GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE -ErrorAction SilentlyContinue
        }
        Write-Ok 'GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE (User environment) removed again (it was not set before installation)'
    }
}

# ---------------------------------------------------------------- restore (menu 2)

function Invoke-Proxy429Restore {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head 'Restore the pre-install Grok config (the backup taken at first install)'
    if (-not (Test-Path -LiteralPath $BackupDir)) {
        Die "Backup directory not found:`n  $BackupDir`nNothing to restore - this script was probably never run, or was already restored."
    }

    $hadConfig = Test-Path -LiteralPath $BackupConfig

    Write-Host ''
    if ($hadConfig) {
        Write-Host "Restore $ConfigPath from the pre-install backup and delete the backup directory?"
        Write-Warn2 'Changes made to config.toml after installation will be lost.'
    } else {
        Write-Host 'config.toml did not exist before installation; delete it and the backup directory?'
    }
    $ans = ''
    try {
        $ans = Read-Host 'Type y to continue, anything else to cancel'
    } catch {
        Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
    }
    if (("$ans").Trim() -notmatch '^(?i)y(es)?$') {
        Write-Host 'Cancelled; no files were modified.'
        return
    }

    if ($hadConfig) {
        if (-not (Test-Path -LiteralPath $BackupConfig)) {
            Die "Backup is corrupt: missing $BackupConfig"
        }
        # Write beside the target and rename over it: a workspace folder synced by a client (Synology
        # Drive and friends) can replay a truncate-and-stream copy as the previous or a half file.
        $restoreTmp = "${ConfigPath}.restore-tmp.$PID"
        try {
            Copy-Item -LiteralPath $BackupConfig -Destination $restoreTmp -Force
            Move-Item -LiteralPath $restoreTmp -Destination $ConfigPath -Force
        } catch {
            if (Test-Path -LiteralPath $restoreTmp) { Remove-Item -LiteralPath $restoreTmp -Force }
            Die 'Failed to restore config.toml'
        }
        if (-not (Test-SameBytes $BackupConfig $ConfigPath)) {
            Die 'config.toml does not match the backup after the restore; a folder-sync client may have replayed the old file - wait for it to settle and retry.'
        }
        Write-Ok 'config.toml restored'
    } else {
        if (Test-Path -LiteralPath $ConfigPath) { Remove-Item -LiteralPath $ConfigPath -Force }
        Write-Ok 'config.toml deleted (it did not exist before installation)'
    }

    # The install persists a placeholder XAI_API_KEY at User scope when none was
    # set; the marker records that. Remove it again only when the current value
    # is still the placeholder - a value the user set or changed stays.
    $XaiMarker = Join-Path $BackupDir 'xai-api-key-created'
    if (Test-Path -LiteralPath $XaiMarker) {
        $placeholder = (Get-Content -LiteralPath $XaiMarker -Raw -Encoding UTF8).Trim()
        $current = [Environment]::GetEnvironmentVariable('XAI_API_KEY', 'User')
        if ($placeholder -ne '' -and $current -eq $placeholder) {
            [Environment]::SetEnvironmentVariable('XAI_API_KEY', $null, 'User')
            if ($env:XAI_API_KEY -eq $placeholder) { Remove-Item Env:XAI_API_KEY -ErrorAction SilentlyContinue }
            Write-Ok 'XAI_API_KEY (User environment) removed again (the install had created it as the placeholder)'
        } elseif ($current) {
            Write-Dim 'XAI_API_KEY (User environment) changed since installation; left in place'
        }
    }

    # config.toml (including [auto_mode].prompt_type) was already restored above.
    # Also clean up a legacy 2.3.0 User environment value only when its marker exists
    # and the value was not changed afterwards.
    try {
        Restore-AutoReviewPromptType
    } catch {
        Write-Warn2 "Could not restore GROK_AGENT_HOST_AUTO_MODE_PROMPT_TYPE: $_"
    }

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; Grok config is back to its pre-install state.'
    Write-Host ''
    Write-Warn2 'Fully quit Grok and its background service, then start Grok again for this to take effect (config.toml is read at startup)'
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
# retained = "after_request" is set. All other content is preserved (the whole file is rewritten: UTF-8
# without BOM, LF line endings). Asked in Invoke-Proxy429Main and again here when
# BaseUrl is still empty; keeping this one prompt in order preserves piped-input
# automation.
function Read-BaseUrl {
    Write-Host ''
    Write-Dim 'Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)'
    try {
        $script:BaseUrl = (Read-Host "base_url [default $DEFAULT_BASE_URL]").Trim()
    } catch {
        Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
    }
    if ($script:BaseUrl -eq '') { $script:BaseUrl = $DEFAULT_BASE_URL }
}

function Invoke-Proxy429Install {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head 'Configuring Grok for the proxy (addresses only; the model picker keeps Grok''s native catalog)'

    # ---- base_url

    if ($BAKED_BASE_URL -ne '') {
        $script:BaseUrl = $BAKED_BASE_URL
    } elseif ($script:BaseUrl -eq '') {
        Read-BaseUrl
    }
    $script:BaseUrl = $script:BaseUrl.Trim().TrimEnd('/')
    if (-not (Test-BaseUrl $script:BaseUrl)) { Die 'Invalid base_url (expected http(s)://host[:port][/path], no quotes, backslashes or spaces).' }

    Resolve-WindowSettings

    # ---- built-in model ids (per-model context windows)
    # Enumeration failure must not abort the install: the address, the feature
    # switch and the session-wide compact threshold are still worth writing.
    # The null filter matters: the function signals failure by returning $null,
    # and @($null) is a one-element array holding $null (which would crash the
    # per-model loops on ContainsKey($null) instead of taking the warning path).
    $ModelIds = @(Get-BuiltinModelIds | Where-Object { $null -ne $_ -and "$_" -ne '' })
    if ($ModelIds.Count -eq 0) {
        $ModelIds = @()
        Write-Warn2 'Could not list Grok''s built-in models (grok models is missing, failed, or listed nothing); per-model context_window writes are skipped. The session-wide compact threshold is still written.'
    }

    # ---- backup (first run only; later runs keep the original pre-install backup)

    if (-not (Test-Path -LiteralPath $BackupDir)) {
        New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
        if (Test-Path -LiteralPath $ConfigPath) {
            # Atomic copy (tmp + rename) with read-back checks before and after the rename: a
            # folder-sync client can replay a truncate-and-stream copy as the previous or a half
            # file. On any mismatch the just-created backup directory is removed again - a retry
            # must redo the backup, not keep (and later restore) a torn file.
            $backupTmp = "${BackupConfig}.tmp.$PID"
            $copyOk = $false
            $copyThrew = $false
            try {
                Copy-Item -LiteralPath $ConfigPath -Destination $backupTmp -Force
                if (Test-SameBytes $ConfigPath $backupTmp) {
                    Move-Item -LiteralPath $backupTmp -Destination $BackupConfig -Force
                    $copyOk = $true
                }
            } catch {
                $copyThrew = $true
            } finally {
                if (Test-Path -LiteralPath $backupTmp) { Remove-Item -LiteralPath $backupTmp -Force }
            }
            if (-not $copyOk) {
                Remove-Item -LiteralPath $BackupDir -Recurse -Force
                if ($copyThrew) { Die 'Failed to back up config.toml' }
                Die 'The config.toml backup copy does not match its source; a folder-sync client may have replayed the file - wait for it to settle and retry.'
            }
            $readBackOk = $false
            try { $readBackOk = Test-SameBytes $ConfigPath $BackupConfig } catch { $readBackOk = $false }
            if (-not $readBackOk) {
                Remove-Item -LiteralPath $BackupDir -Recurse -Force
                Die 'The config.toml backup does not match its source; a folder-sync client may have replayed the file - wait for it to settle and retry.'
            }
            Write-Ok "Backed up config.toml -> $BackupConfig"
        } else {
            Write-Warn2 'config.toml does not exist; a new one will be created'
        }
    } else {
        Write-Dim "Existing backup kept: $BackupDir"
    }

    # ---- read

    $Lines = @()
    if (Test-Path -LiteralPath $ConfigPath) {
        $raw = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8
        if ($null -eq $raw) { $raw = '' }
        $raw = $raw -replace "`r`n", "`n"
        $raw = $raw.TrimEnd("`n")
        if ($raw -ne '') { $Lines = $raw -split "`n" }
    }

    # ---- managed id set: previous manifest + pre-install [models] values

    $Managed = @(Read-ManagedFromManifest)
    $BackupModels = Read-BackupModelsKeys

    $Out    = New-Object System.Collections.Generic.List[string]
    $Report = New-Object System.Collections.Generic.List[string]
    $script:Depth = 0
    $script:MlState = ''
    $script:idx = 0
    $inModels = $false
    $modelsFound = $false
    $inEndpoints = $false
    $endpointsFound = $false
    $seenXabu = $false
    $inFeatures = $false
    $featuresFound = $false
    $seenRemoteFetch = $false
    $seenHeader = $false
    $skipSection = $false
    # cache-friendly: [compaction.pruning] retained = "after_request" (only when the option is baked in)
    $inCompaction = $false
    $inPruning = $false
    $pruningFound = $false
    $seenRetained = $false
    $pruningConflict = ''   # non-empty: the config defines compaction.pruning implicitly; appending would be invalid TOML
    # session-wide compact threshold: [session] auto_compact_threshold_percent
    $inSession = $false
    $sessionFound = $false
    $seenAutoCompact = $false
    $sessionConflict = ''   # non-empty: the config defines session implicitly; appending would be invalid TOML
    # auto-review prompt type: [auto_mode] prompt_type = "bare_instructions"
    $inAutoMode = $false
    $autoModeFound = $false
    $seenPromptType = $false
    $autoModeConflict = ''   # non-empty: the config defines auto_mode implicitly; appending would be invalid TOML
    # per-model context windows: [model."<id>"] context_window for each enumerated id
    $inModelTable = $false
    $inModelWindow = ''     # enumerated id of the [model."<id>"] table being scanned
    $seenContextWindow = $false
    $ModelSeen = @{}
    $ModelConflict = @{}

    function Consume-Block {
        while ($script:idx -lt $Lines.Count) {
            Update-ScanState $Lines[$script:idx]
            $script:idx++
            if (-not $script:MlState -and $script:Depth -eq 0) { break }
        }
    }

    function Flush-SectionKeys {
        if ($inEndpoints) {
            if (-not $seenXabu) { $Out.Add("xai_api_base_url = `"$($script:BaseUrl)`""); $seenXabu = $true; $Report.Add('Added endpoints.xai_api_base_url') }
        }
        if ($inFeatures) {
            if (-not $seenRemoteFetch) { $Out.Add('remote_fetch = false'); $seenRemoteFetch = $true; $Report.Add('Added features.remote_fetch = false (no startup model-list fetch)') }
        }
        if ($inPruning) {
            if ($CacheFriendly -and -not $seenRetained) {
                $Out.Add('retained = "after_request"')
                $seenRetained = $true
                $Report.Add('Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)')
            }
        }
        if ($inSession) {
            if (-not $seenAutoCompact) {
                $Out.Add("auto_compact_threshold_percent = $($script:CompactPercent)")
                $seenAutoCompact = $true
                $Report.Add("Added session.auto_compact_threshold_percent = $($script:CompactPercent)")
            }
        }
        if ($inAutoMode) {
            if (-not $seenPromptType) {
                $Out.Add('prompt_type = "bare_instructions"')
                $seenPromptType = $true
                $Report.Add('Added auto_mode.prompt_type = "bare_instructions"')
            }
        }
        if ($inModelWindow -ne '') {
            if (-not $seenContextWindow) {
                $Out.Add("context_window = $($script:CtxWindow)")
                $seenContextWindow = $true
                $Report.Add("Added model.`"$inModelWindow`" context_window = $($script:CtxWindow)")
            }
        }
    }

    while ($script:idx -lt $Lines.Count) {
        $line = $Lines[$script:idx]
        $trimmed = $line.Trim()

        $isHeader = (-not $script:MlState) -and ($script:Depth -eq 0) -and $trimmed.StartsWith('[')

        if ($isHeader) {
            $seenHeader = $true
            Flush-SectionKeys
            $inModels = $false
            $inEndpoints = $false
            $inFeatures = $false
            $inCompaction = $false
            $inPruning = $false
            $inSession = $false
            $inAutoMode = $false
            $inModelTable = $false
            $inModelWindow = ''
            $rawHdr = $trimmed
            $close = $rawHdr.IndexOf(']')
            if ($close -gt 0) { $rawHdr = $rawHdr.Substring(0, $close + 1) }
            $rawHdr = $rawHdr.TrimStart('[').TrimEnd(']').Trim()
            # Whitespace is stripped too: TOML allows it around the dots in a table
            # header, so [compaction . pruning] must classify as compaction.pruning.
            $hdr = ($rawHdr.Replace('"','').Replace("'",'') -replace '\s','')
            $skipSection = $false
            $entryID = ''
            if ($hdr -clike 'model.*') { $entryID = $hdr.Substring(6) }
            # A managed id matches only when the header denotes the same TOML key this
            # script wrote: the literal quoted "model.<id>", or bare model.<id> when
            # the id has no dot (a bare dotted key like [model.<model-id>] is a nested
            # table, not the literal key, and stays as user content).
            $managedHit = $false
            if ($entryID -ne '' -and ($Managed -ccontains $entryID)) {
                if ($rawHdr -ceq "model.`"$entryID`"") { $managedHit = $true }
                elseif ($entryID -notmatch '\.' -and $rawHdr -ceq "model.$entryID") { $managedHit = $true }
            }
            if ($managedHit) {
                $skipSection = $true
                # drop the blank separator line that preceded the removed section, so repeated
                # runs do not pile up empty lines where managed sections used to be
                if ($Out.Count -gt 0 -and $Out[$Out.Count - 1] -eq '') { $Out.RemoveAt($Out.Count - 1) }
                $Report.Add("Removed old [$hdr] (written by an earlier proxy429 setup)")
            } elseif ($hdr -ceq 'models') {
                $inModels = $true
                $modelsFound = $true
            } elseif ($hdr -ceq 'endpoints') {
                $inEndpoints = $true
                $endpointsFound = $true
                $seenXabu = $false
            } elseif ($hdr -ceq 'features') {
                $inFeatures = $true
                $featuresFound = $true
                $seenRemoteFetch = $false
            } elseif ($hdr -ceq 'compaction.pruning') {
                $inPruning = $true
                $pruningFound = $true
                $seenRetained = $false
            } elseif ($hdr -ceq 'compaction') {
                $inCompaction = $true
            } elseif ($hdr -ceq 'session') {
                $inSession = $true
                $sessionFound = $true
                $seenAutoCompact = $false
            } elseif ($hdr -ceq 'auto_mode') {
                $inAutoMode = $true
                $autoModeFound = $true
                $seenPromptType = $false
            } elseif ($hdr -ceq 'model') {
                $inModelTable = $true
            }
            # Existing [model."<id>"] tables for the enumerated built-in models:
            # only the literal quoted header denotes that key (a bare
            # model.<model-id> is a nested table, not the literal id).
            if (-not $managedHit -and $entryID -ne '' -and ($ModelIds -ccontains $entryID)) {
                if ($rawHdr -ceq "model.`"$entryID`"") { $inModelWindow = $entryID }
                elseif ($entryID -notmatch '\.' -and $rawHdr -ceq "model.$entryID") { $inModelWindow = $entryID }
                if ($inModelWindow -ne '') {
                    $seenContextWindow = $false
                    $ModelSeen[$entryID] = $true
                }
            }
            Update-ScanState $line
            $script:idx++
            if (-not $skipSection) { $Out.Add($line) }
            continue
        }

        if ($skipSection) { Update-ScanState $line; $script:idx++; continue }

        # A top-level dotted key or inline table (endpoints.models_base_url = ...,
        # models = {...}, features = {...}) creates the same TOML table implicitly,
        # and a later explicit header would make the file invalid TOML. Refuse
        # instead of appending a duplicate table. The key path comparison strips
        # quotes and spaces so "models" = {...} and models={...} are seen too.
        if (-not $seenHeader -and -not $script:MlState -and $script:Depth -eq 0) {
            if ((Get-TomlKeyPath $trimmed) -cmatch '^(models|endpoints|features)(\.|$)') {
                Die "config.toml defines '$trimmed' before any table header, which creates the models/endpoints/features table implicitly; appending an explicit table would be invalid TOML. Rewrite it as an explicit table and re-run (no files were modified)."
            }
        }

        # Same implicit-definition danger for the window edits: a top-level
        # 'session'/'model' assignment or dotted key defines that table, so a
        # later explicit header would be invalid TOML. Skip only that edit and
        # warn instead of refusing the whole install.
        if (-not $seenHeader -and -not $script:MlState -and $script:Depth -eq 0) {
            $topPath = Get-TomlKeyPath $trimmed
            if ($topPath -cmatch '^session(\.|$)') {
                $sessionConflict = "config.toml defines '$trimmed' before any table header, which makes an explicit [session] table invalid TOML"
            }
            if ($topPath -cmatch '^auto_mode(\.|$)') {
                $autoModeConflict = "config.toml defines '$trimmed' before any table header, which makes an explicit [auto_mode] table invalid TOML"
            }
            if ($topPath -ceq 'model') {
                foreach ($id in $ModelIds) {
                    $ModelConflict[$id] = "config.toml defines '$trimmed' before any table header, which makes an explicit [model.`"$id`"] table invalid TOML"
                }
            } else {
                foreach ($id in $ModelIds) {
                    if ($topPath -ceq "model.$id" -or $topPath.StartsWith("model.$id.")) {
                        $ModelConflict[$id] = "config.toml defines '$trimmed' before any table header, which makes an explicit [model.`"$id`"] table invalid TOML"
                    }
                }
            }
        }
        if ($inModelTable -and -not $script:MlState -and $script:Depth -eq 0) {
            $relPath = Get-TomlKeyPath $trimmed
            foreach ($id in $ModelIds) {
                if ($relPath -ceq $id -or $relPath.StartsWith($id + '.')) {
                    $ModelConflict[$id] = "config.toml defines '$trimmed' inside [model], which makes an explicit [model.`"$id`"] table invalid TOML"
                }
            }
        }

        # Same implicit-definition danger for the cache-friendly append: a top-level
        # 'compaction' assignment or anything under compaction.pruning (or, inside
        # [compaction], a 'pruning' assignment or anything under pruning) makes an
        # explicit [compaction.pruning] table invalid TOML. Sibling keys such as
        # compaction.keep_last_n_turns = 5 are fine: TOML allows a subtable of a
        # table created by dotted keys. Warn and skip that one edit instead of
        # refusing the whole install.
        if ($CacheFriendly -and -not $pruningFound -and $pruningConflict -eq '') {
            if (-not $script:MlState -and $script:Depth -eq 0) {
                $kp = Get-TomlKeyPath $trimmed
                if (-not $seenHeader) {
                    if ($kp -cmatch '^compaction$' -or $kp -cmatch '^compaction\.pruning(\.|$)') {
                        $pruningConflict = "config.toml defines '$trimmed' before any table header, which makes an explicit [compaction.pruning] table invalid TOML"
                    }
                } elseif ($inCompaction) {
                    if ($kp -cmatch '^pruning(\.|$)') {
                        $pruningConflict = "config.toml defines '$trimmed' inside [compaction], which makes an explicit [compaction.pruning] table invalid TOML"
                    }
                }
            }
        }

        # The key rewrites below apply only at scanner state zero: inside a multi-line
        # string or array a line that looks like "key = value" is content, not a key,
        # and Consume-Block would swallow the rest of the string/array.
        if ($inModels -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'default' -or $k -ceq 'web_search') {
                $oldv = Get-TomlValue $trimmed
                # Only values this script's earlier versions wrote (one representative
                # name per routes pattern, recorded in the manifest) are touched; a
                # user's own setting stays byte for byte.
                if ($Managed -ccontains (Get-TomlStringVal $oldv)) {
                    Consume-Block
                    $bv = ''
                    if ($BackupModels.ContainsKey($k)) { $bv = $BackupModels[$k] }
                    if ($bv -ne '') {
                        $Out.Add("$k = $bv")
                        $Report.Add("Restored models.$k from the pre-install backup: $(Format-Val $bv)")
                    } else {
                        $Report.Add("Removed models.$k = $(Format-Val $oldv) (written by an earlier proxy429 setup)")
                    }
                    continue
                }
            }
        }

        if ($inEndpoints -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'models_base_url') {
                # The key's mere presence suppresses Grok's built-in model catalog, whoever wrote
                # it (earlier versions of this script included), so it must go for the picker to show native ids.
                $oldv = Get-TomlValue $trimmed
                Consume-Block
                $Report.Add("Removed endpoints.models_base_url: $(Format-Val $oldv) (Grok keeps its built-in model catalog; chat and search follow xai_api_base_url)")
                continue
            }
            if ($k -ceq 'xai_api_base_url') {
                $oldv = Get-TomlValue $trimmed
                $newv = "`"$($script:BaseUrl)`""
                Consume-Block
                $Out.Add("$k = $newv")
                $seenXabu = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote endpoints.${k}: $(Format-Val $oldv) -> $newv") }
                continue
            }
        }

        if ($inFeatures -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'remote_fetch') {
                $oldv = Get-TomlValue $trimmed
                Consume-Block
                $Out.Add('remote_fetch = false')
                $seenRemoteFetch = $true
                if ($oldv -ne 'false') { $Report.Add("Rewrote features.remote_fetch: $(Format-Val $oldv) -> false (client keeps its built-in model catalog)") }
                continue
            }
        }

        if ($inPruning -and $CacheFriendly -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'retained') {
                $oldv = Get-TomlValue $trimmed
                $newv = '"after_request"'
                Consume-Block
                $Out.Add("retained = $newv")
                $seenRetained = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote compaction.pruning.retained: $(Format-Val $oldv) -> $newv (cache-friendly)") }
                else { $Report.Add("Kept compaction.pruning.retained = $newv (cache-friendly)") }
                continue
            }
        }

        if ($inSession -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'auto_compact_threshold_percent') {
                $oldv = Get-TomlValue $trimmed
                $newv = "$($script:CompactPercent)"
                Consume-Block
                $Out.Add("auto_compact_threshold_percent = $newv")
                $seenAutoCompact = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote session.auto_compact_threshold_percent: $(Format-Val $oldv) -> $newv") }
                else { $Report.Add("Kept session.auto_compact_threshold_percent = $newv") }
                continue
            }
        }
        if ($inAutoMode -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'prompt_type') {
                $oldv = Get-TomlValue $trimmed
                $newv = '"bare_instructions"'
                Consume-Block
                $Out.Add("prompt_type = $newv")
                $seenPromptType = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote auto_mode.prompt_type: $(Format-Val $oldv) -> $newv") }
                else { $Report.Add("Kept auto_mode.prompt_type = $newv") }
                continue
            }
        }

        if ($inModelWindow -ne '' -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'context_window') {
                $oldv = Get-TomlValue $trimmed
                $newv = "$($script:CtxWindow)"
                Consume-Block
                $Out.Add("context_window = $newv")
                $seenContextWindow = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote model.`"$inModelWindow`" context_window: $(Format-Val $oldv) -> $newv") }
                else { $Report.Add("Kept model.`"$inModelWindow`" context_window = $newv") }
                continue
            }
        }

        $Out.Add($line)
        Update-ScanState $line
        $script:idx++
    }

    if ($inEndpoints -or $inFeatures -or $inPruning -or $inSession -or $inAutoMode -or $inModelWindow -ne '') { Flush-SectionKeys }

    # cache=0: undo the cache-friendly edit a previous run made. Only the value this script writes is
    # touched (a user's own retained survives), and the header goes only when the table would be left
    # with nothing but blank lines — any other key or comment keeps it.
    $CacheRemoved = ''      # '' / 'key' / 'table' (for the closing summary)
    if ($CacheOff) {
        $hdrIdx = -1
        for ($i = 0; $i -lt $Out.Count; $i++) {
            $t = $Out[$i].Trim()
            if (-not $t.StartsWith('[')) { continue }
            if (($ci = $t.IndexOf(']')) -gt 0) { $t = $t.Substring(0, $ci + 1) }
            $t = ($t.TrimStart('[').TrimEnd(']').Trim().Replace('"','').Replace("'",'') -replace '\s','')
            if ($t -ceq 'compaction.pruning') { $hdrIdx = $i; break }
        }
        if ($hdrIdx -ge 0) {
            $endIdx = $Out.Count
            for ($i = $hdrIdx + 1; $i -lt $Out.Count; $i++) {
                if ($Out[$i].Trim().StartsWith('[')) { $endIdx = $i; break }
            }
            $drop = New-Object System.Collections.Generic.List[int]
            $others = 0
            for ($i = $hdrIdx + 1; $i -lt $endIdx; $i++) {
                $t = $Out[$i].Trim()
                if ($t -eq '') { continue }
                $k = ''
                $v = ''
                if (-not $t.StartsWith('#')) {
                    $eq = $t.IndexOf('=')
                    if ($eq -gt 0) {
                        $k = $t.Substring(0, $eq).Trim().Replace('"','').Replace("'",'').Trim()
                        $v = $t.Substring($eq + 1).Trim()
                    }
                }
                if ($k -ceq 'retained' -and ($v -ceq '"after_request"' -or $v -ceq "'after_request'")) { $drop.Add($i); continue }
                $others++
            }
            if ($drop.Count -gt 0) {
                if ($others -eq 0) {
                    # Keep the blank line that separated the table from the previous section (it becomes
                    # the separator below); a table that was the last thing in the file leaves a trailing blank.
                    for ($i = $endIdx - 1; $i -ge $hdrIdx; $i--) { $Out.RemoveAt($i) }
                    while ($Out.Count -gt 0 -and $Out[$Out.Count - 1].Trim() -eq '') { $Out.RemoveAt($Out.Count - 1) }
                    $CacheRemoved = 'table'
                    $Report.Add('Removed [compaction.pruning] (cache-friendly off; the table held only retained)')
                } else {
                    for ($i = $drop.Count - 1; $i -ge 0; $i--) { $Out.RemoveAt($drop[$i]) }
                    $CacheRemoved = 'key'
                    $Report.Add('Removed compaction.pruning.retained (cache-friendly off; other keys kept)')
                }
            }
        }
    }

    # No [endpoints] table at all: append one. xai_api_base_url alone redirects both the
    # chat lane and the built-in web-search sub-client (measured with Grok Build 1.0.100:
    # every native model config follows it). models_base_url is deliberately not written:
    # its mere presence makes the client skip its built-in model catalog, so the picker
    # would come up empty - there is no model list on the proxy to replace it with.
    if (-not $endpointsFound) {
        $Out.Add('')
        $Out.Add('[endpoints]')
        $Out.Add("xai_api_base_url = `"$($script:BaseUrl)`"")
    }

    # No [features] table at all: append one with remote_fetch off. With the fetch
    # off the client never requests a model list and keeps its own built-in
    # catalog, so the picker shows native grok ids that grow with client
    # upgrades and the proxy routes them via the routes patterns.
    if (-not $featuresFound) {
        $Out.Add('')
        $Out.Add('[features]')
        $Out.Add('remote_fetch = false')
    }

    # Cache-friendly option (web console checkbox): [compaction.pruning] retained = "after_request"
    # stops the client replacing old tool results on every prompt, so requests below half the context
    # window keep their cached prefix. An existing table was already handled in the scan; without a
    # table, append one - unless the config defines compaction.pruning implicitly (then skip + warn).
    if ($CacheFriendly) {
        if (-not $pruningFound) {
            if ($pruningConflict -ne '') {
                Write-Warn2 "Cache-friendly edit skipped: $pruningConflict. Fix the config and re-run if you want it."
            } else {
                $Out.Add('')
                $Out.Add('[compaction.pruning]')
                $Out.Add('retained = "after_request"')
                $Report.Add('Added [compaction.pruning] retained = "after_request" (cache-friendly)')
            }
        }
    }

    # Session-wide compact threshold: [session] auto_compact_threshold_percent.
    # An existing [session] table was handled in the scan; without one, append -
    # unless the config defines session implicitly (then skip + warn).
    if (-not $sessionFound) {
        if ($sessionConflict -ne '') {
            Write-Warn2 "Compact-threshold edit skipped: $sessionConflict. Fix the config and re-run if you want it."
        } else {
            $Out.Add('')
            $Out.Add('[session]')
            $Out.Add("auto_compact_threshold_percent = $($script:CompactPercent)")
            $Report.Add("Added [session] auto_compact_threshold_percent = $($script:CompactPercent)")
        }
    }

    # Auto-review prompt type: [auto_mode] prompt_type = "bare_instructions".
    # Written on every install, independent of cache-friendly. Restore reverts it
    # together with config.toml from the pre-install backup.
    if (-not $autoModeFound) {
        if ($autoModeConflict -ne '') {
            Write-Warn2 "Auto-review prompt-type edit skipped: $autoModeConflict. Fix the config and re-run if you want it."
        } else {
            $Out.Add('')
            $Out.Add('[auto_mode]')
            $Out.Add('prompt_type = "bare_instructions"')
            $Report.Add('Added [auto_mode] prompt_type = "bare_instructions" (auto-review omits the recent conversation)')
        }
    }

    # Per-model context windows for every enumerated built-in id: existing
    # [model."<id>"] tables were rewritten in the scan; missing ones are appended
    # as explicit quoted headers (a bare model.<model-id> would be a nested table,
    # not the literal model id). [models] is never written.
    $windowsSkipped = @()
    foreach ($id in $ModelIds) {
        if ($ModelSeen.ContainsKey($id)) { continue }
        if ($ModelConflict.ContainsKey($id)) {
            $windowsSkipped += $id
            Write-Warn2 "Context-window edit skipped for model '$id': $($ModelConflict[$id])."
            continue
        }
        $Out.Add('')
        $Out.Add("[model.`"$id`"]")
        $Out.Add("context_window = $($script:CtxWindow)")
        $Report.Add("Added [model.`"$id`"] context_window = $($script:CtxWindow)")
    }

    # ---- atomic write

    $Tmp = Join-Path $GrokHomeDir ("config.toml.proxy429-tmp." + $PID)
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Tmp, (($Out -join "`n") + "`n"), $utf8NoBom)
    Move-Item -LiteralPath $Tmp -Destination $ConfigPath -Force

    # ---- manifest for the next run's cleanup. The managed id set is emptied on
    # purpose: the window tables this version writes are keyed by the client's own
    # model ids and rewritten in place, and a stale id set would delete a
    # [model.<id>] section the user creates afterwards by hand. (An interrupted
    # earlier run leaves the old ids in place, so a re-run cleans up.)
    # Atomic (tmp + move) and LF, like the config: an in-place write can be seen
    # and replayed half-done by a sync-client filter driver, and CRLF would make
    # the sh script read the last id with a trailing CR.
    $orig = if (Test-Path -LiteralPath $BackupConfig) { '1' } else { '0' }
    $managedLine = 'managed_models='
    $tmpManifest = $Manifest + '.proxy429-tmp.' + $PID
    [System.IO.File]::WriteAllText($tmpManifest, ("original_config_existed=$orig`n" + $managedLine + "`n"), $utf8NoBom)
    Move-Item -LiteralPath $tmpManifest -Destination $Manifest -Force
    $readBack = Get-Content -LiteralPath $Manifest | Where-Object { $_ -like 'managed_models=*' } | Select-Object -First 1
    if ($readBack -ne $managedLine) {
        Die "manifest readback mismatch at $Manifest (got '$readBack'); a sync client may be interfering with files in this directory. The config was written; clean up the manifest manually before re-running."
    }

    # ---- report

    Write-Host ''
    foreach ($r in $Report) { Write-Dim "  - $r" }
    Write-Ok "config.toml written: $ConfigPath"
    Write-Dim  "  base_url = $($script:BaseUrl)"
    Write-Dim  '  [endpoints] xai_api_base_url -> the proxy (chat lane and built-in web search; Grok keeps its built-in model catalog)'
    Write-Dim  '  [features] remote_fetch = false (Grok keeps its own model catalog; the /model picker shows native grok ids)'
    if ($CacheFriendly -and ($pruningFound -or $pruningConflict -eq '')) {
        Write-Dim  '  [compaction.pruning] retained = "after_request" (cache-friendly: prompts below half the context window keep their cached prefix)'
    }
    if ($sessionFound -or $sessionConflict -eq '') {
        Write-Dim  "  [session] auto_compact_threshold_percent = $($script:CompactPercent) (compact at this percentage of a model's context window)"
    }
    if ($autoModeFound -or $autoModeConflict -eq '') {
        Write-Dim  '  [auto_mode] prompt_type = "bare_instructions" (Auto permission review omits the recent conversation)'
    }
    if ($CacheRemoved -eq 'table') {
        Write-Dim  '  [compaction.pruning] removed (cache-friendly off; the table held only retained)'
    } elseif ($CacheRemoved -eq 'key') {
        Write-Dim  '  [compaction.pruning] retained removed (cache-friendly off; other keys kept)'
    } elseif ($CacheOff) {
        Write-Dim  '  [compaction.pruning] already clean (cache-friendly off; nothing to remove)'
    }
    if ($ModelIds.Count -gt 0) {
        $AppliedIds = @()
        foreach ($id in $ModelIds) {
            if (-not ($windowsSkipped -contains $id)) { $AppliedIds += $id }
        }
        if ($AppliedIds.Count -gt 0) {
            Write-Dim  ("  [model.*] context_window = {0} on {1} built-in models: {2}" -f $script:CtxWindow, $AppliedIds.Count, ($AppliedIds -join ', '))
        }
        Write-Dim  '  Re-run this install after upgrading Grok so newly added built-in models also get the context window.'
    }
    Write-Host ''
    Write-Ok 'Configuration complete.'

    # ---- XAI_API_KEY placeholder
    # Grok attaches XAI_API_KEY to its requests (the proxy does not verify it);
    # persist the placeholder at User scope when nothing is set. An existing key
    # is never overwritten.
    if (-not $env:XAI_API_KEY -and -not [Environment]::GetEnvironmentVariable('XAI_API_KEY', 'User')) {
        try {
            [Environment]::SetEnvironmentVariable('XAI_API_KEY', $BEARER_TOKEN, 'User')
            $env:XAI_API_KEY = $BEARER_TOKEN
            $XaiMarker = Join-Path $BackupDir 'xai-api-key-created'
            $markerTmp = Join-Path $BackupDir ('xai-api-key-created.tmp.' + $PID)
            [System.IO.File]::WriteAllText($markerTmp, $BEARER_TOKEN + "`n", $utf8NoBom)
            Move-Item -LiteralPath $markerTmp -Destination $XaiMarker -Force
            Write-Ok "XAI_API_KEY (User environment) set to the placeholder '$BEARER_TOKEN' (the proxy does not verify it)"
        } catch {
            Write-Warn2 "Could not persist XAI_API_KEY; set it before starting Grok: `$env:XAI_API_KEY='$BEARER_TOKEN'"
        }
    } else {
        Write-Dim 'XAI_API_KEY already set; left unchanged'
    }

    # [auto_mode] prompt_type was written into config.toml above; no environment variable is needed.
    Write-Host ''
    Write-Warn2 'Fully quit Grok and its background service, then start Grok again for this to take effect (config.toml and prompt_type are read by Grok and its background review service at startup)'
}

# ---------------------------------------------------------------- menu + entry

function Invoke-Proxy429Main {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head "Grok Build <-> Proxy429 one-click setup  v$SCRIPT_VERSION"
    Write-Dim  "Grok config directory: $GrokHomeDir"

    # The .grok directory is the only hard prerequisite (every file we touch lives in it)
    if (-not (Test-Path -LiteralPath $GrokHomeDir -PathType Container)) {
        Die @"
Grok config directory not found:
  $GrokHomeDir
Please install and run Grok Build once (the first run creates this directory), or set
the GROK_HOME environment variable and retry.
"@
    }

    if ($BAKED_ACTION -eq 'restore') {
        Invoke-Proxy429Restore
        return
    }

    # web-console variant (install/update): the address is baked in, run without
    # prompts (old console URLs may also carry model/catalog/search/native
    # parameters; they are ignored - this version sets no default model)
    if ($BAKED_BASE_URL -ne '') {
        Invoke-Proxy429Install
        return
    }

    Write-Host ''
    Write-Host 'Choose an action:'
    Write-Host '  1. Write the proxy config (Grok keeps its built-in model names)'
    Write-Host '  2. Restore the pre-install backup (discards edits made after installation)'
    Write-Host ''
    $choice = ''
    $attempt = 0
    while ($true) {
        try { $choice = Read-Host 'Enter 1 / 2' } catch {
            Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
        }
        $choice = ("$choice").Trim()
        if ($choice -in @('1','2')) { break }
        $attempt++
        if ($attempt -ge 3) { Die 'Invalid choice; exiting (no files were modified).' }
        Write-Warn2 'Invalid input; please enter 1 or 2.'
    }
    switch ($choice) {
        '1' { Read-BaseUrl }
        '2' { Invoke-Proxy429Restore; return }
    }

    Invoke-Proxy429Install
}

# ---------------------------------------------------------------- entry point

try {
    Invoke-Proxy429Main
} catch {
    if ("$_" -ne $ABORT_SENTINEL) { throw }
    # Die already printed the error; keep a non-zero exit code when run as a file (never exit in the iex case)
    if ($PSCommandPath) { exit 1 }
}
