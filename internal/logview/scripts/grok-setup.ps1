<#
Grok Build <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\grok-setup.ps1
  (usually you run the command shown on the web console Grok section:
     irm '<proxy-address>/__groksetup.ps1?...' | iex
   with the address/model baked in for the current config - the install runs
   without prompts; the restore variant asks for confirmation)

Menu (interactive variant without baked parameters):
  1 = use codex-fable (matches the codex-fable* route group in the shipped config template)
  3 = custom model name (one representative name per routes pattern)
  9 = restore the pre-install backup (discards edits made after installation)

Structure follows the Codex one-click script: backup/restore + surgical
config.toml rewrite (section-aware line scanner) + atomic write. The proxy does
not verify the client token (each route's api field injects the real upstream
key), so api_key is a placeholder and there is no key prompt.

The written catalog entries carry:
  - api_backend = "responses" (routed through the proxy's Responses listener)
  - context_window (Grok defaults custom entries to 200,000 tokens without it)
  - reasoning_efforts (without a menu Grok never sends reasoning.effort, so the
    conversation shows no effort; the proxy echoes the effort back - the pinned
    level when a route pin applies, else the client's selection)
  - a separate "<default>-search" entry with supports_backend_search = true,
    pointed to by [models] web_search, so Grok's hosted web_search runs through
    the same route (the proxy translates it to the upstream's native search).
#>

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '1.0.0'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'
$BACKUP_DIRNAME   = 'backup-proxy429'
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it
$DEFAULT_MODEL    = 'codex-fable'
$EFFORTS_LINE     = 'reasoning_efforts = ["low", "medium", "high", "xhigh", "max"]'
$DEFAULT_EFFORT   = 'high'

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); non-empty values skip
# the corresponding prompts, so paste-and-run works. BAKED_MODEL = __restore__
# goes straight to restore; BAKED_CATALOG is a comma-separated model list (one
# representative name per routes pattern), all written as [model.<name>]
# entries; BAKED_SEARCH is "<entry>:<wire-model>" for the web_search entry.
$BAKED_BASE_URL = ''
$BAKED_MODEL    = ''
$BAKED_CATALOG  = ''
$BAKED_SEARCH   = ''
$BAKED_CONTEXT_WINDOW = ''

$ContextWindow = 262144
if ($BAKED_CONTEXT_WINDOW -ne '') { $ContextWindow = [int]$BAKED_CONTEXT_WINDOW }

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

$script:ModelSlug = ''   # selected default entry
$script:BaseUrl   = ''   # asked at install time or baked in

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

$GrokHomeDir = if ($env:GROK_HOME) { $env:GROK_HOME } else { Join-Path $HOME '.grok' }
$ConfigPath  = Join-Path $GrokHomeDir 'config.toml'
$BackupDir   = Join-Path $GrokHomeDir $BACKUP_DIRNAME
$BackupConfig = Join-Path $BackupDir 'config.toml'
$Manifest    = Join-Path $BackupDir 'manifest.txt'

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

function Format-Val {
    param([string]$v)
    if ($v.Length -gt 58) { return $v.Substring(0, 58) + '...' }
    return $v
}

# ---------------------------------------------------------------- managed sections

# One [model.<name>] table per catalog name, plus the web_search entry. All
# proxy-managed: re-running the script replaces them wholesale.
function Build-ModelSections {
    param([string[]]$Names, [string]$SearchEntry, [string]$SearchWire)
    $sb = [System.Text.StringBuilder]::new()
    foreach ($n in $Names) {
        [void]$sb.AppendLine('')
        [void]$sb.AppendLine("[model.$n]")
        [void]$sb.AppendLine("model = `"$n`"")
        [void]$sb.AppendLine("name = `"$n`"")
        [void]$sb.AppendLine("base_url = `"$($script:BaseUrl)`"")
        [void]$sb.AppendLine('api_backend = "responses"')
        [void]$sb.AppendLine("api_key = `"$BEARER_TOKEN`"")
        [void]$sb.AppendLine("context_window = $ContextWindow")
        [void]$sb.AppendLine($EFFORTS_LINE)
    }
    [void]$sb.AppendLine('')
    [void]$sb.AppendLine("[model.$SearchEntry]")
    [void]$sb.AppendLine("model = `"$SearchWire`"")
    [void]$sb.AppendLine("name = `"$SearchEntry`"")
    [void]$sb.AppendLine("base_url = `"$($script:BaseUrl)`"")
    [void]$sb.AppendLine('api_backend = "responses"')
    [void]$sb.AppendLine("api_key = `"$BEARER_TOKEN`"")
    [void]$sb.AppendLine('supports_backend_search = true')
    # AppendLine uses Environment.NewLine (CRLF on Windows PowerShell 5.1); the rest of the
    # config is handled as LF only, so normalize here instead of writing a mixed-line-ending file
    return (($sb.ToString() -replace "`r`n", "`n").TrimEnd("`n") + "`n")
}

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

# ---------------------------------------------------------------- restore (menu 9)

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
    if ($ans -notin @('y','Y','yes','YES')) {
        Write-Host 'Cancelled; no files were modified.'
        return
    }

    if ($hadConfig) {
        if (-not (Test-Path -LiteralPath $BackupConfig)) {
            Die "Backup is corrupt: missing $BackupConfig"
        }
        Copy-Item -LiteralPath $BackupConfig -Destination $ConfigPath -Force
        Write-Ok 'config.toml restored'
    } else {
        if (Test-Path -LiteralPath $ConfigPath) { Remove-Item -LiteralPath $ConfigPath -Force }
        Write-Ok 'config.toml deleted (it did not exist before installation)'
    }

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; Grok config is back to its pre-install state.'
    Write-Host ''
    Write-Warn2 'Restart Grok for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [models] default/web_search/default_reasoning_effort are
# set, every managed [model.<id>] section is replaced with fresh entries, and
# everything else keeps its content (the whole file is rewritten: UTF-8 without
# BOM, LF line endings).
function Invoke-Proxy429Install {
    param([string[]]$Catalog, [string]$SearchEntry, [string]$SearchWire)
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head "Configuring Grok for the proxy (default model: $($script:ModelSlug))"

    # ---- base_url

    if ($BAKED_BASE_URL -ne '') {
        $script:BaseUrl = $BAKED_BASE_URL
    } else {
        Write-Host ''
        Write-Dim 'Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)'
        try {
            $script:BaseUrl = (Read-Host "base_url [default $DEFAULT_BASE_URL]").Trim()
        } catch {
            Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
        }
        if ($script:BaseUrl -eq '') { $script:BaseUrl = $DEFAULT_BASE_URL }
    }
    $script:BaseUrl = $script:BaseUrl.TrimEnd('/')
    if ($script:BaseUrl -notmatch '^https?://') {
        Die "base_url must start with http:// or https://; exiting (no files were modified)."
    }
    if ($script:BaseUrl -match '"') { Die 'base_url must not contain double quotes.' }

    # ---- backup (first run only; later runs keep the original pre-install backup)

    if (-not (Test-Path -LiteralPath $BackupDir)) {
        New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
        if (Test-Path -LiteralPath $ConfigPath) {
            Copy-Item -LiteralPath $ConfigPath -Destination $BackupConfig -Force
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

    # ---- managed id set: previous manifest + this run's entries

    $Managed = @(Read-ManagedFromManifest)
    foreach ($n in $Catalog) { if ($Managed -notcontains $n) { $Managed += $n } }
    if ($Managed -notcontains $SearchEntry) { $Managed += $SearchEntry }

    $Out    = New-Object System.Collections.Generic.List[string]
    $Report = New-Object System.Collections.Generic.List[string]
    $script:Depth = 0
    $script:MlState = ''
    $script:idx = 0
    $inModels = $false
    $modelsFound = $false
    $seenDefault = $false
    $seenSearch = $false
    $seenEffort = $false
    $skipSection = $false

    function Consume-Block {
        while ($script:idx -lt $Lines.Count) {
            Update-ScanState $Lines[$script:idx]
            $script:idx++
            if (-not $script:MlState -and $script:Depth -eq 0) { break }
        }
    }

    while ($script:idx -lt $Lines.Count) {
        $line = $Lines[$script:idx]
        $trimmed = $line.Trim()

        $isHeader = (-not $script:MlState) -and ($script:Depth -eq 0) -and $trimmed.StartsWith('[')

        if ($isHeader) {
            if ($inModels) {
                if (-not $seenDefault) { $Out.Add("default = `"$($script:ModelSlug)`""); $seenDefault = $true }
                if (-not $seenSearch)  { $Out.Add("web_search = `"$SearchEntry`""); $seenSearch = $true }
                if (-not $seenEffort)  { $Out.Add("default_reasoning_effort = `"$DEFAULT_EFFORT`""); $seenEffort = $true }
                $inModels = $false
            }
            $hdr = $trimmed
            $close = $hdr.IndexOf(']')
            if ($close -gt 0) { $hdr = $hdr.Substring(0, $close + 1) }
            $hdr = $hdr.TrimStart('[').TrimEnd(']').Trim().Replace('"','').Replace("'",'')
            $skipSection = $false
            $entryID = ''
            if ($hdr -like 'model.*') { $entryID = $hdr.Substring(6) }
            if ($entryID -ne '' -and ($Managed -contains $entryID)) {
                $skipSection = $true
                # drop the blank separator line that preceded the replaced section, so repeated
                # runs do not pile up empty lines where managed sections used to be
                if ($Out.Count -gt 0 -and $Out[$Out.Count - 1] -eq '') { $Out.RemoveAt($Out.Count - 1) }
                $Report.Add("Replaced old [$hdr]")
            } elseif ($hdr -eq 'models') {
                $inModels = $true
                $modelsFound = $true
                $seenDefault = $false
                $seenSearch = $false
                $seenEffort = $false
            }
            Update-ScanState $line
            $script:idx++
            if (-not $skipSection) { $Out.Add($line) }
            continue
        }

        if ($skipSection) { Update-ScanState $line; $script:idx++; continue }

        if ($inModels) {
            $k = Get-TomlKey $line
            if ($k -eq 'default') {
                $oldv = Get-TomlValue $trimmed
                $newv = "`"$($script:ModelSlug)`""
                Consume-Block
                $Out.Add("default = $newv")
                $seenDefault = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote default: $(Format-Val $oldv) -> $newv") }
                continue
            }
            if ($k -eq 'web_search') {
                $oldv = Get-TomlValue $trimmed
                $newv = "`"$SearchEntry`""
                Consume-Block
                $Out.Add("web_search = $newv")
                $seenSearch = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote web_search: $(Format-Val $oldv) -> $newv") }
                continue
            }
            if ($k -eq 'default_reasoning_effort') {
                $seenEffort = $true
                $Report.Add("Kept default_reasoning_effort = $(Format-Val (Get-TomlValue $trimmed))")
            }
        }

        $Out.Add($line)
        Update-ScanState $line
        $script:idx++
    }

    if ($inModels) {
        if (-not $seenDefault) { $Out.Add("default = `"$($script:ModelSlug)`""); $seenDefault = $true }
        if (-not $seenSearch)  { $Out.Add("web_search = `"$SearchEntry`""); $seenSearch = $true }
        if (-not $seenEffort)  { $Out.Add("default_reasoning_effort = `"$DEFAULT_EFFORT`""); $seenEffort = $true }
    }

    # No [models] table at all: append one. (Appending, not prepending: in TOML a
    # bare key after a table header belongs to that table, so a prepended [models]
    # would swallow any pre-existing top-level keys.)
    if (-not $modelsFound) {
        $Out.Add('')
        $Out.Add('[models]')
        $Out.Add("default = `"$($script:ModelSlug)`"")
        $Out.Add("web_search = `"$SearchEntry`"")
        $Out.Add("default_reasoning_effort = `"$DEFAULT_EFFORT`"")
    }

    # ---- append fresh managed sections

    $sectionsText = Build-ModelSections -Names $Catalog -SearchEntry $SearchEntry -SearchWire $SearchWire
    if ($Out.Count -gt 0 -and $Out[$Out.Count - 1] -ne '') { $Out.Add('') }
    foreach ($sl in ($sectionsText.TrimEnd("`n") -split "`n")) { $Out.Add($sl) }

    # ---- atomic write

    $Tmp = Join-Path $GrokHomeDir ("config.toml.proxy429-tmp." + $PID)
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Tmp, (($Out -join "`n") + "`n"), $utf8NoBom)
    Move-Item -LiteralPath $Tmp -Destination $ConfigPath -Force

    # ---- manifest for the next run's cleanup (original_config_existed is derivable from
    # whether the backup holds a config.toml, so the manifest only has to carry the id set)

    $orig = if (Test-Path -LiteralPath $BackupConfig) { '1' } else { '0' }
    Set-Content -LiteralPath $Manifest -Encoding ASCII -Value @(
        "original_config_existed=$orig",
        ('managed_models=' + (($Managed | Where-Object { $_ }) -join ','))
    )

    # ---- report

    Write-Host ''
    foreach ($r in $Report) { Write-Dim "  - $r" }
    Write-Ok "config.toml written: $ConfigPath"
    Write-Dim  "  default = $($script:ModelSlug), web_search = $SearchEntry"
    Write-Dim  "  model entries: $($Catalog -join ', ')  (+ $SearchEntry)"
    Write-Dim  "  base_url = $($script:BaseUrl), context_window = $ContextWindow"
    Write-Host ''
    Write-Ok 'Configuration complete.'
    Write-Host ''
    Write-Warn2 'Restart Grok / start a new session for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- menu + entry

function Invoke-Proxy429Main {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head "Grok Build <-> Proxy429 one-click setup  v$SCRIPT_VERSION"
    Write-Dim  "Grok config directory: $GrokHomeDir"

    if ($BAKED_MODEL -eq '__restore__') {
        Invoke-Proxy429Restore
        return
    }

    # ---- inputs: baked (web console) or interactive

    $catalog = @()
    $searchEntry = ''
    $searchWire = ''

    if ($BAKED_MODEL -ne '') {
        $script:ModelSlug = $BAKED_MODEL
        if ($BAKED_CATALOG -ne '') { $catalog = @($BAKED_CATALOG -split ',') } else { $catalog = @($BAKED_MODEL) }
        if ($BAKED_SEARCH -ne '') {
            $sp = $BAKED_SEARCH -split ':'
            if ($sp.Count -ne 2) { Die "BAKED_SEARCH must be <entry>:<wire-model>; got '$BAKED_SEARCH'." }
            $searchEntry = $sp[0]
            $searchWire = $sp[1]
        }
        Write-Ok "Target model (set by the web-console variant): $($script:ModelSlug)"
    } else {
        Write-Host ''
        Write-Host 'Choose an action:'
        Write-Host "  1. Use $($script:DEFAULT_MODEL) (matches the $($script:DEFAULT_MODEL)* route group in the shipped config template)"
        Write-Host '  3. Custom model name (matched against the proxy routes patterns)'
        Write-Host '  9. Restore the pre-install backup (discards edits made after installation)'
        Write-Host ''
        $choice = ''
        $attempt = 0
        while ($true) {
            try { $choice = Read-Host 'Enter 1 / 3 / 9' } catch {
                Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
            }
            if ($choice -in @('1','3','9')) { break }
            $attempt++
            if ($attempt -ge 3) { Die 'Invalid choice; exiting (no files were modified).' }
            Write-Warn2 'Invalid input; please enter 1, 3 or 9.'
        }
        switch ($choice) {
            '1' { $script:ModelSlug = $script:DEFAULT_MODEL }
            '3' {
                try {
                    $script:ModelSlug = (Read-Host 'Enter a model name (matched against the proxy routes patterns)').Trim()
                } catch {
                    Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
                }
            }
            '9' { Invoke-Proxy429Restore; return }
        }
        $catalog = @($script:ModelSlug)
    }

    # Entry ids become [model.<id>] table names and are pattern-matched by the proxy routes,
    # so only bare-key-safe characters are accepted (no quotes, *, ., /, :, whitespace).
    $nameRE = '^[A-Za-z0-9_-]{1,64}$'
    if ($script:ModelSlug -notmatch $nameRE) {
        Die "Invalid model name '$($script:ModelSlug)' (allowed: letters, digits, _ and -, at most 64)."
    }
    $clean = @()
    foreach ($n in $catalog) {
        $n = $n.Trim()
        if ($n -notmatch $nameRE -or $n -eq '__restore__') {
            Die "Invalid catalog entry '$n' (allowed: letters, digits, _ and -, at most 64; __restore__ reserved)."
        }
        if ($clean -notcontains $n) { $clean += $n }
    }
    if ($clean.Count -eq 0) { Die 'Catalog is empty.' }
    if ($clean -notcontains $script:ModelSlug) { $clean += $script:ModelSlug }
    $catalog = $clean

    if ($searchEntry -eq '') { $searchEntry = $script:ModelSlug + '-search' }
    # The search entry id must not shadow a catalog entry: same table name would merge
    while ($catalog -contains $searchEntry) { $searchEntry += '-search' }
    if ($searchWire -eq '') { $searchWire = $script:ModelSlug + '-search' }

    Invoke-Proxy429Install -Catalog $catalog -SearchEntry $searchEntry -SearchWire $searchWire
}

# ---------------------------------------------------------------- entry point

try {
    Invoke-Proxy429Main
} catch {
    if ("$_" -ne $ABORT_SENTINEL) { throw }
    # Die already printed the error; keep a non-zero exit code when run as a file (never exit in the iex case)
    if ($PSCommandPath) { exit 1 }
}
