<#
Grok Build <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\grok-setup.ps1
  (usually you run the command shown on the web console Grok section:
     irm '<proxy-address>/__groksetup.ps1?...' | iex
   with the address baked in for the current config - the install runs
   without prompts; the restore variant asks for confirmation)

Menu (interactive variant without baked parameters):
  1 = configure Grok Build for this proxy (asks for the address)
  9 = restore the pre-install backup (discards edits made after installation)

Structure follows the Codex one-click script: backup/restore + surgical
config.toml rewrite (section-aware line scanner) + atomic write. The proxy does
not verify the client token (each route's api field injects the real upstream
key), so no key prompt exists here.

The script writes addresses only - it never writes a model name:

  [endpoints] xai_api_base_url      public-API base: both the chat lane and Grok's
                                    built-in web-search sub-client follow it, so
                                    every model config (built-in ids like
                                    grok-4.6 and ids a future Grok Build release
                                    adds) stays on the proxy with no re-run
  [features]  remote_fetch = false  disable the startup model-list fetch: the
                                    client keeps its own built-in catalog (the
                                    /model picker shows Grok's native ids, which
                                    grow with client upgrades), and the proxy
                                    routes those native names via the routes
                                    patterns

Any [endpoints] models_base_url (including one left behind by earlier versions
of this script, or one written by hand) is removed: its mere presence makes
Grok skip its built-in model catalog (field test with Grok Build 1.0.100 - with
the key the picker lists no models at all; without it the picker shows
grok-4.6 (default) + grok-4.5 while the chat lane still follows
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
their cached prompt prefix survives across turns. Without the option the table
is left untouched. A config that already defines compaction.pruning implicitly
(a top-level dotted key naming the table itself, or an inline table) cannot
take an explicit table header; the script warns and skips that one edit instead
of writing invalid TOML.
#>

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '2.0.0'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'
$BACKUP_DIRNAME   = 'backup-proxy429'
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); a non-empty base
# skips the menu, so paste-and-run works. BAKED_MODEL only ever carries the
# __restore__ sentinel: the handler drops every other model value (old console
# URLs may still carry one) and the script writes no model names.
$BAKED_BASE_URL = ''
$BAKED_MODEL    = ''
$BAKED_CACHE_FRIENDLY = ''

$CacheFriendly = ($BAKED_CACHE_FRIENDLY -eq '1')

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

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

function Test-SameBytes {
    param([string]$A, [string]$B)
    $ba = [System.IO.File]::ReadAllBytes($A)
    $bb = [System.IO.File]::ReadAllBytes($B)
    if ($ba.Length -ne $bb.Length) { return $false }
    for ($i = 0; $i -lt $ba.Length; $i++) { if ($ba[$i] -ne $bb[$i]) { return $false } }
    return $true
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

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; Grok config is back to its pre-install state.'
    Write-Host ''
    Write-Warn2 'Restart Grok for this to take effect (config.toml is only read at session start)'
}

# ---------------------------------------------------------------- install / update

# Rewrites the config: [endpoints] xai_api_base_url points at the proxy, any
# [endpoints] models_base_url (including one written by earlier versions of this
# script) is removed (its presence would empty Grok's built-in model catalog),
# [features] remote_fetch is set to false, model entries and [models] default/web_search left behind by
# earlier versions of this script are removed (values the pre-install backup had
# are restored), and with the cache-friendly option baked in [compaction.pruning]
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
    $script:BaseUrl = $script:BaseUrl.TrimEnd('/')
    if ($script:BaseUrl -notmatch '^https?://') {
        Die "base_url must start with http:// or https://; exiting (no files were modified)."
    }
    if ($script:BaseUrl -match '"') { Die 'base_url must not contain double quotes.' }
    if ($script:BaseUrl -match '\\') { Die 'base_url must not contain backslashes.' }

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
            # the id has no dot (a bare dotted key like [model.grok-4.6] is a nested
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

        $Out.Add($line)
        Update-ScanState $line
        $script:idx++
    }

    if ($inEndpoints -or $inFeatures -or $inPruning) { Flush-SectionKeys }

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

    # ---- atomic write

    $Tmp = Join-Path $GrokHomeDir ("config.toml.proxy429-tmp." + $PID)
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Tmp, (($Out -join "`n") + "`n"), $utf8NoBom)
    Move-Item -LiteralPath $Tmp -Destination $ConfigPath -Force

    # ---- manifest for the next run's cleanup. The managed id set is emptied on
    # purpose: this version writes no model entries, and a stale id set would
    # delete a [model.<id>] section the user creates afterwards by hand. (An
    # interrupted earlier run leaves the old ids in place, so a re-run cleans up.)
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

    # web-console variant (install/update): the address is baked in, run without prompts
    # (old console URLs may also carry model/catalog/search/ctx parameters; they are
    # ignored - this version writes no model names)
    if ($BAKED_BASE_URL -ne '') {
        Invoke-Proxy429Install
        return
    }

    Write-Host ''
    Write-Host 'Choose an action:'
    Write-Host '  1. Configure Grok Build for this proxy (writes addresses only; model names stay native)'
    Write-Host '  9. Restore the pre-install backup (discards edits made after installation)'
    Write-Host ''
    $choice = ''
    $attempt = 0
    while ($true) {
        try { $choice = Read-Host 'Enter 1 / 9' } catch {
            Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
        }
        if ($choice -in @('1','9')) { break }
        $attempt++
        if ($attempt -ge 3) { Die 'Invalid choice; exiting (no files were modified).' }
        Write-Warn2 'Invalid input; please enter 1 or 9.'
    }
    switch ($choice) {
        '1' { Read-BaseUrl }
        '9' { Invoke-Proxy429Restore; return }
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
