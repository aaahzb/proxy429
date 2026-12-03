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

The written config also carries [endpoints] models_base_url = <proxy>. Every
model config inherits base_url from it - the built-in models, fetched models,
and ids a future Grok Build version introduces that this script has never
seen - so the native grok models keep hitting the proxy after client upgrades,
with no re-run. The startup model-list fetch authenticates with XAI_API_KEY
(any non-empty value works; the proxy does not verify it); the script persists
a placeholder at User scope when no key is set, so the fetch succeeds without
an xAI account.

With the web console's "cache-friendly" option baked in (BAKED_CACHE_FRIENDLY=1),
the script also makes two edits that keep the upstream prompt prefix cacheable,
each rewriting its key in place when the table exists and appending the table
otherwise. [compaction.pruning] retained = "after_request" stops requests below
half the context window from replacing old tool results, so their cached prompt
prefix survives across turns. [features] title_refresh = false disables the
early-session title refresh (an exported GROK_TITLE_REFRESH outranks
config.toml): that request replays the whole conversation without the tools
list, so its prompt never matches the main conversation's cached prefix and pays
full price for the history on every early turn. Without the
option both tables are left untouched. A config that already defines either
table implicitly (a top-level dotted key naming the table itself, or an inline
table) cannot take an explicit table header; the script warns and skips that
one edit instead of writing invalid TOML.
#>

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '1.4.0'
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
$BAKED_CACHE_FRIENDLY = ''

$ContextWindow = 262144
if ($BAKED_CONTEXT_WINDOW -ne '') { $ContextWindow = [int]$BAKED_CONTEXT_WINDOW }

$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')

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

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; Grok config is back to its pre-install state.'
    Write-Host ''
    Write-Warn2 'Restart Grok for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [models] default/web_search/default_reasoning_effort and
# [endpoints] models_base_url are set, every managed [model.<id>] section is
# replaced with fresh entries, and with the cache-friendly option baked in,
# [compaction.pruning] retained = "after_request" and [features]
# title_refresh = false are set. All other content is preserved (the whole file
# is rewritten: UTF-8 without BOM, LF line endings).
# Asked in Invoke-Proxy429Main and again in Invoke-Proxy429Install when BaseUrl
# is still empty; keeping this one prompt in order preserves piped-input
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
    param([string[]]$Catalog, [string]$SearchEntry, [string]$SearchWire)
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head "Configuring Grok for the proxy (default model: $($script:ModelSlug))"

    # ---- base_url

    if ($BAKED_BASE_URL -ne '') {
        $script:BaseUrl = $BAKED_BASE_URL
    } elseif ($script:BaseUrl -eq '') {
        Read-BaseUrl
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
    # TOML table keys are case-sensitive, so every managed-set comparison uses the
    # case-sensitive -c* operators (same behavior as the sh script and the page JS)
    foreach ($n in $Catalog) { if ($Managed -cnotcontains $n) { $Managed += $n } }
    if ($Managed -cnotcontains $SearchEntry) { $Managed += $SearchEntry }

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
    $inEndpoints = $false
    $endpointsFound = $false
    $seenMbu = $false
    $seenHeader = $false
    $skipSection = $false
    # cache-friendly: [compaction.pruning] retained = "after_request" (only when the option is baked in)
    $inCompaction = $false
    $inPruning = $false
    $pruningFound = $false
    $seenRetained = $false
    $pruningConflict = ''   # non-empty: the config defines compaction.pruning implicitly; appending would be invalid TOML
    # cache-friendly: [features] title_refresh = false (only when the option is baked in)
    $inFeatures = $false
    $featuresFound = $false
    $seenTitleRefresh = $false
    $featuresConflict = ''   # non-empty: the config defines features implicitly; appending would be invalid TOML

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
            $seenHeader = $true
            if ($inModels) {
                if (-not $seenDefault) { $Out.Add("default = `"$($script:ModelSlug)`""); $seenDefault = $true }
                if (-not $seenSearch)  { $Out.Add("web_search = `"$SearchEntry`""); $seenSearch = $true }
                if (-not $seenEffort)  { $Out.Add("default_reasoning_effort = `"$DEFAULT_EFFORT`""); $seenEffort = $true }
                $inModels = $false
            }
            if ($inEndpoints) {
                if (-not $seenMbu) { $Out.Add("models_base_url = `"$($script:BaseUrl)`""); $seenMbu = $true }
                $inEndpoints = $false
            }
            if ($inPruning) {
                if ($CacheFriendly -and -not $seenRetained) {
                    $Out.Add('retained = "after_request"')
                    $seenRetained = $true
                    $Report.Add('Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)')
                }
                $inPruning = $false
            }
            if ($inFeatures) {
                if ($CacheFriendly -and -not $seenTitleRefresh) {
                    $Out.Add('title_refresh = false')
                    $seenTitleRefresh = $true
                    $Report.Add('Added title_refresh = false to existing [features] (cache-friendly)')
                }
                $inFeatures = $false
            }
            $inCompaction = $false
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
            # script writes: the literal quoted "model.<id>", or bare model.<id> when
            # the id has no dot (a bare dotted key like [model.grok-4.6] is a nested
            # table, not the literal key, and stays as user content). The quoted form
            # also cleans up the [model."<id>"] overrides that older script versions
            # wrote for built-in takeovers, which the current version no longer emits.
            $managedHit = $false
            if ($entryID -ne '' -and ($Managed -ccontains $entryID)) {
                if ($rawHdr -ceq "model.`"$entryID`"") { $managedHit = $true }
                elseif ($entryID -notmatch '\.' -and $rawHdr -ceq "model.$entryID") { $managedHit = $true }
            }
            if ($managedHit) {
                $skipSection = $true
                # drop the blank separator line that preceded the replaced section, so repeated
                # runs do not pile up empty lines where managed sections used to be
                if ($Out.Count -gt 0 -and $Out[$Out.Count - 1] -eq '') { $Out.RemoveAt($Out.Count - 1) }
                $Report.Add("Replaced old [$hdr]")
            } elseif ($hdr -ceq 'models') {
                $inModels = $true
                $modelsFound = $true
                $seenDefault = $false
                $seenSearch = $false
                $seenEffort = $false
            } elseif ($hdr -ceq 'endpoints') {
                $inEndpoints = $true
                $endpointsFound = $true
                $seenMbu = $false
            } elseif ($hdr -ceq 'compaction.pruning') {
                $inPruning = $true
                $pruningFound = $true
                $seenRetained = $false
            } elseif ($hdr -ceq 'compaction') {
                $inCompaction = $true
            } elseif ($hdr -ceq 'features') {
                $inFeatures = $true
                $featuresFound = $true
                $seenTitleRefresh = $false
            }
            Update-ScanState $line
            $script:idx++
            if (-not $skipSection) { $Out.Add($line) }
            continue
        }

        if ($skipSection) { Update-ScanState $line; $script:idx++; continue }

        # A top-level dotted key or inline table (endpoints.models_base_url = ...,
        # models = {...}) creates the same TOML table implicitly, and a later
        # explicit [endpoints]/[models] header would make the file invalid TOML.
        # Refuse instead of appending a duplicate table. The key path comparison
        # strips quotes and spaces so "models" = {...} and models={...} are seen too.
        if (-not $seenHeader -and -not $script:MlState -and $script:Depth -eq 0) {
            if ((Get-TomlKeyPath $trimmed) -cmatch '^(models|endpoints)(\.|$)') {
                Die "config.toml defines '$trimmed' before any table header, which creates the models/endpoints table implicitly; appending an explicit table would be invalid TOML. Rewrite it as an explicit [models] / [endpoints] table and re-run (no files were modified)."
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

        # Same implicit-definition danger for the cache-friendly [features] append:
        # a top-level 'features' assignment or any features.* dotted key / inline
        # table creates the features table implicitly, and a later explicit
        # [features] header would make the file invalid TOML. Unlike pruning there
        # is no sibling exception - [features] itself is the table being appended,
        # so every top-level features.* definition conflicts. Warn and skip that
        # one edit instead of refusing the whole install.
        if ($CacheFriendly -and -not $featuresFound -and $featuresConflict -eq '') {
            if (-not $script:MlState -and $script:Depth -eq 0 -and -not $seenHeader) {
                $kp = Get-TomlKeyPath $trimmed
                if ($kp -cmatch '^features(\.|$)') {
                    $featuresConflict = "config.toml defines '$trimmed' before any table header, which makes an explicit [features] table invalid TOML"
                }
            }
        }

        # The key rewrites below apply only at scanner state zero: inside a multi-line
        # string or array a line that looks like "key = value" is content, not a key,
        # and Consume-Block would swallow the rest of the string/array.
        if ($inModels -and -not $script:MlState -and $script:Depth -eq 0) {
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

        if ($inEndpoints -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'models_base_url') {
                $oldv = Get-TomlValue $trimmed
                $newv = "`"$($script:BaseUrl)`""
                Consume-Block
                $Out.Add("models_base_url = $newv")
                $seenMbu = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote endpoints.models_base_url: $(Format-Val $oldv) -> $newv") }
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

        if ($inFeatures -and $CacheFriendly -and -not $script:MlState -and $script:Depth -eq 0) {
            $k = Get-TomlKey $line
            if ($k -ceq 'title_refresh') {
                $oldv = Get-TomlValue $trimmed
                $newv = 'false'
                Consume-Block
                $Out.Add("title_refresh = $newv")
                $seenTitleRefresh = $true
                if ($oldv -ne $newv) { $Report.Add("Rewrote features.title_refresh: $(Format-Val $oldv) -> $newv (cache-friendly)") }
                else { $Report.Add("Kept features.title_refresh = $newv (cache-friendly)") }
                continue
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
    if ($inEndpoints) {
        if (-not $seenMbu) { $Out.Add("models_base_url = `"$($script:BaseUrl)`""); $seenMbu = $true }
    }
    if ($inPruning -and $CacheFriendly -and -not $seenRetained) {
        $Out.Add('retained = "after_request"')
        $seenRetained = $true
        $Report.Add('Added retained = "after_request" to existing [compaction.pruning] (cache-friendly)')
    }
    if ($inFeatures -and $CacheFriendly -and -not $seenTitleRefresh) {
        $Out.Add('title_refresh = false')
        $seenTitleRefresh = $true
        $Report.Add('Added title_refresh = false to existing [features] (cache-friendly)')
    }

    # No [endpoints] table at all: append one. models_base_url is the upgrade-proof
    # redirect - every model config inherits it, including built-in ids a future
    # Grok Build release introduces that this script has never seen, so a client
    # update cannot strand the native grok models on xAI's endpoint.
    if (-not $endpointsFound) {
        $Out.Add('')
        $Out.Add('[endpoints]')
        $Out.Add("models_base_url = `"$($script:BaseUrl)`"")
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

    # Cache-friendly option (web console checkbox): [features] title_refresh = false disables the
    # early-session title refresh - a request that replays the whole conversation without the tools
    # list, so its prompt never matches the main conversation's cached prefix and the history is
    # paid full price on every early turn. An existing [features] table was already handled in the
    # scan; without a table, append one - unless the config defines features implicitly (then skip + warn).
    if ($CacheFriendly) {
        if (-not $featuresFound) {
            if ($featuresConflict -ne '') {
                Write-Warn2 "Cache-friendly edit skipped: $featuresConflict. Fix the config and re-run if you want it."
            } else {
                $Out.Add('')
                $Out.Add('[features]')
                $Out.Add('title_refresh = false')
                $Report.Add('Added [features] title_refresh = false (cache-friendly)')
            }
        }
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

    # Atomic (tmp + move) and LF, like the config: an in-place write can be seen
    # and replayed half-done by a sync-client filter driver, and CRLF would make
    # the sh script read the last id with a trailing CR.
    $orig = if (Test-Path -LiteralPath $BackupConfig) { '1' } else { '0' }
    $managedLine = 'managed_models=' + (($Managed | Where-Object { $_ }) -join ',')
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
    Write-Dim  "  default = $($script:ModelSlug), web_search = $SearchEntry"
    Write-Dim  "  model entries: $($Catalog -join ', ')  (+ $SearchEntry)"
    Write-Dim  "  base_url = $($script:BaseUrl), context_window = $ContextWindow"
    Write-Dim  "  [endpoints] models_base_url = $($script:BaseUrl) (all built-in and future model ids inherit it, so client upgrades stay on the proxy)"
    if ($CacheFriendly -and ($pruningFound -or $pruningConflict -eq '')) {
        Write-Dim  '  [compaction.pruning] retained = "after_request" (cache-friendly: prompts below half the context window keep their cached prefix)'
    }
    if ($CacheFriendly -and ($featuresFound -or $featuresConflict -eq '')) {
        Write-Dim  '  [features] title_refresh = false (cache-friendly: no early-session title refresh - its tool-less history request always pays full price)'
    }
    Write-Host ''
    Write-Ok 'Configuration complete.'

    # ---- XAI_API_KEY for the startup model-list fetch
    # Grok authenticates the fetch with XAI_API_KEY (the proxy does not verify
    # it); without it the fetch fails. Persist the placeholder at User scope when
    # nothing is set; an existing key is never overwritten.
    if (-not $env:XAI_API_KEY -and -not [Environment]::GetEnvironmentVariable('XAI_API_KEY', 'User')) {
        try {
            [Environment]::SetEnvironmentVariable('XAI_API_KEY', $BEARER_TOKEN, 'User')
            $env:XAI_API_KEY = $BEARER_TOKEN
            $XaiMarker = Join-Path $BackupDir 'xai-api-key-created'
            $markerTmp = Join-Path $BackupDir ('xai-api-key-created.tmp.' + $PID)
            [System.IO.File]::WriteAllText($markerTmp, $BEARER_TOKEN + "`n", $utf8NoBom)
            Move-Item -LiteralPath $markerTmp -Destination $XaiMarker -Force
            Write-Ok "XAI_API_KEY (User environment) set to the placeholder '$BEARER_TOKEN' for the model-list fetch (the proxy does not verify it)"
        } catch {
            Write-Warn2 "Could not persist XAI_API_KEY; set it before starting Grok so the model-list fetch succeeds: `$env:XAI_API_KEY='$BEARER_TOKEN'"
        }
    } else {
        Write-Dim 'XAI_API_KEY already set; left unchanged'
    }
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

        if ($BAKED_BASE_URL -eq '') { Read-BaseUrl }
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
        if ($n -notmatch $nameRE -or $n -ceq '__restore__') {
            Die "Invalid catalog entry '$n' (allowed: letters, digits, _ and -, at most 64; __restore__ reserved)."
        }
        if ($clean -cnotcontains $n) { $clean += $n }
    }
    if ($clean.Count -eq 0) { Die 'Catalog is empty.' }
    if ($clean -cnotcontains $script:ModelSlug) { $clean += $script:ModelSlug }
    $catalog = $clean

    if ($searchEntry -eq '') { $searchEntry = $script:ModelSlug + '-search' }
    # The search entry id must not shadow a catalog entry: same table name would
    # merge
    while ($catalog -ccontains $searchEntry) { $searchEntry += '-search' }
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
