<#
Codex <-> Proxy429 one-click setup (Windows)

Usage:
  powershell -ExecutionPolicy Bypass -File .\codex-setup.ps1
  (usually you run the command shown on the web console Config tab:
     irm '<proxy-address>/__codexsetup.ps1?...' | iex
   with the address and the context-window settings baked in for the current
   config - the install runs without prompts)

The script has exactly two actions:
  1. Write the proxy config (Codex keeps its own built-in model names)
  2. Restore the pre-install state

Install rebuilds config.toml from scratch as a fresh Codex install plus this
script's provider wiring:
  - only permission settings (approval_policy, sandbox_mode, ...), project
    trust sections ([projects.*]) and the Windows sandbox mode survive;
  - model pins, other model providers (deepseek, ...) and client-state
    sections ([tui], [desktop], [plugins.*], [mcp_servers.*],
    [marketplaces.*], [features], ...) are dropped;
  - no model is written: Codex chooses its own built-in model names;
  - the bundled model catalog is read from the installed Codex
    (`codex debug models --bundled`), copied to proxy429-models.json and
    pointed at by model_catalog_json. Every entry gets
    use_responses_lite = false and supports_search_tool = true, so Codex
    declares its native Responses web_search tool instead of the
    standalone /alpha/search path. Model names, personalities, tool mode
    and context windows stay exactly as this Codex release ships them;
  - model_context_window and model_auto_compact_token_limit come from the
    console's shared context-window / compact-threshold row (defaults 262144
    tokens and 95% -> floor(262144 * 95 / 100) = 249036).
Chat history (sessions, sqlite state) is never touched. The file before each
rerun's rewrite is snapshotted to backup-proxy429/config.toml.prev.

The first install records a manifest in backup-proxy429/manifest.txt; the
restore action puts config.toml back exactly as it was before the first
install (or deletes it if it did not exist), deletes the capability catalog
this script wrote, puts a quarantined models.json back and deletes the backup
directory.

Structure follows DeepSeek's official codex-deepseek-setup script: backup/restore +
surgical config.toml rewrite + atomic writes.
Difference: this proxy does not verify the token (the real upstream key is injected
by the matching route's api field), so there is no API-key prompt, only a placeholder.
#>

# This script often runs via irm | iex in the user's current session, where exit
# would close their terminal window. All aborts go through Die -> throw sentinel,
# swallowed by the try/catch at the entry point; ErrorActionPreference / StrictMode
# are only set inside entry functions, to avoid polluting the user session.

$SCRIPT_VERSION   = '2.1.0'
$PROVIDER_ID      = 'proxy429'
$DEFAULT_BASE_URL = 'http://127.0.0.1:8081/v1'
$BACKUP_DIRNAME   = 'backup-proxy429'
$CATALOG_FILENAME = 'proxy429-models.json'   # script-owned capability catalog
$BEARER_TOKEN     = 'proxy429'   # placeholder; the proxy does not verify it

# Fallback model names, used only when the installed Codex cannot dump its own
# bundled catalog. The normal path copies that catalog, so model names,
# personalities, tool modes and windows always match the installed release.
$BUILTIN_MODELS = @(
    'gpt-6.2-sol',
    'gpt-6.2-astra',
    'gpt-6-astra',
    'gpt-6.1-sol',
    'gpt-6.1-terra',
    'gpt-6-sol',
    'gpt-6-luna',
    'gpt-5.6-sol',
    'gpt-5.6-terra',
    'gpt-5.6-luna',
    'gpt-5.5'
)

# Shared context-window defaults (the console bakes the user's values in).
$DEFAULT_CTX     = 262144
$DEFAULT_COMPACT = 95

# The web-console generated variant replaces these empty strings with real
# values (replacement anchors, do not change the format); a non-empty address
# skips the prompt, so paste-and-run works. BAKED_ACTION = restore goes
# straight to restore; otherwise the install runs non-interactively when the
# address is baked.
$BAKED_BASE_URL = ''
$BAKED_CONTEXT_WINDOW = ''
$BAKED_COMPACT_PERCENT = ''
$BAKED_ACTION = ''

$ABORT_SENTINEL = '__PROXY429_SETUP_ABORT__'

$script:BaseUrl          = ''   # asked at install time or baked in
$script:CtxWindow        = $DEFAULT_CTX
$script:CompactPercent   = $DEFAULT_COMPACT
$script:AutoCompactLimit = 0    # floor(CtxWindow * CompactPercent / 100)
$KEEP_MODEL = '__keep__'   # manifest marker: install writes no model pin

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

# The context window and the compact percentage are shared by all three setup
# scripts; the console validates them too, but the script is published
# standalone, so it re-checks and falls back to the documented defaults.
function Resolve-WindowSettings {
    $script:CtxWindow = $DEFAULT_CTX
    $script:CompactPercent = $DEFAULT_COMPACT
    if ($BAKED_CONTEXT_WINDOW -ne '') {
        if ($BAKED_CONTEXT_WINDOW -notmatch '^[0-9]{1,7}$') {
            Die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
        }
        $n = [long]$BAKED_CONTEXT_WINDOW
        if ($n -lt 4096 -or $n -gt 2000000) {
            Die "Baked context window '$BAKED_CONTEXT_WINDOW' is invalid (expected an integer in 4096..2000000)."
        }
        $script:CtxWindow = $n
    }
    if ($BAKED_COMPACT_PERCENT -ne '') {
        if ($BAKED_COMPACT_PERCENT -notmatch '^[0-9]{1,2}$') {
            Die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
        }
        $n = [long]$BAKED_COMPACT_PERCENT
        if ($n -lt 1 -or $n -gt 99) {
            Die "Baked compact percent '$BAKED_COMPACT_PERCENT' is invalid (expected an integer in 1..99)."
        }
        $script:CompactPercent = $n
    }
    $script:AutoCompactLimit = [long][math]::Floor([double]$script:CtxWindow * [double]$script:CompactPercent / 100.0)
    Write-Dim "Context window $($script:CtxWindow), compact at $($script:CompactPercent)% -> model_auto_compact_token_limit=$($script:AutoCompactLimit)"
}

# ---------------------------------------------------------------- paths

$CodexHomeDir = if ($env:CODEX_HOME) { $env:CODEX_HOME } else { Join-Path $HOME '.codex' }
$ConfigPath   = Join-Path $CodexHomeDir 'config.toml'
$ModelsPath   = Join-Path $CodexHomeDir $CATALOG_FILENAME
$CatalogValue = $ModelsPath -replace '\\', '/'   # TOML strings treat backslash as an escape
$BackupDir    = Join-Path $CodexHomeDir $BACKUP_DIRNAME
$BackupConfig = Join-Path $BackupDir 'config.toml'
$Manifest     = Join-Path $BackupDir 'manifest.txt'

# Rewrite (or append) one key=value line in the install manifest. A rerun uses
# it to keep base_url / model_slug / catalog_value in sync with the files on
# disk: restore only deletes the legacy catalog when catalog_value says the
# script wrote one.
function Update-ManifestValue {
    param([string]$Key, [string]$Value)
    if (-not (Test-Path -LiteralPath $Manifest)) { return }
    $raw = Get-Content -LiteralPath $Manifest -Raw -Encoding UTF8
    if ($null -eq $raw) { $raw = '' }
    $lines = @(($raw -split "`n") | Where-Object { $_ -ne '' -and $_ -notmatch "^$([regex]::Escape($Key))=" })
    $lines += "$Key=$Value"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Manifest, (($lines -join "`n") + "`n"), $utf8NoBom)
}

# ---------------------------------------------------------------- model catalog

# Fallback entry used only when `codex debug models --bundled` is unavailable.
# tool_mode / multi_agent_version keep the desktop app's code-mode surface;
# use_responses_lite = false lets Codex emit the hosted Responses web_search
# tool that this proxy translates to the upstream's native search.
function New-MinimalCatalogEntry {
    param([string]$Slug, [int]$Priority)
    [ordered]@{
        slug                          = $Slug
        display_name                  = $Slug
        description                   = 'Served via Proxy429 local proxy.'
        base_instructions             = 'You are Codex, a coding agent. You and the user share the same workspace and collaborate to achieve the user''s goals.'
        default_reasoning_level       = 'high'
        supported_reasoning_levels    = @(
            [ordered]@{ effort = 'none';   description = 'Disable thinking' },
            [ordered]@{ effort = 'low';    description = 'Light reasoning' },
            [ordered]@{ effort = 'medium'; description = 'Medium reasoning' },
            [ordered]@{ effort = 'high';   description = 'Deep reasoning for complex problems' },
            [ordered]@{ effort = 'max';    description = 'Maximum reasoning depth' }
        )
        shell_type                    = 'shell_command'
        apply_patch_tool_type         = 'freeform'
        minimal_client_version        = '0.144.0'
        visibility                    = 'list'
        supported_in_api              = $true
        priority                      = $Priority
        supports_reasoning_summaries  = $true
        default_reasoning_summary     = 'none'
        support_verbosity             = $false
        truncation_policy             = [ordered]@{ mode = 'tokens'; limit = 10000 }
        supports_parallel_tool_calls  = $false
        supports_image_detail_original = $false
        context_window                = $script:CtxWindow
        max_context_window            = $script:CtxWindow
        effective_context_window_percent = $script:CompactPercent
        experimental_supported_tools  = @()
        input_modalities              = @('text', 'image')
        tool_mode                     = 'code_mode_only'
        multi_agent_version           = 'v2'
        use_responses_lite            = $false
        supports_search_tool          = $true
    }
}

# Copy the catalog shipped with the installed Codex and flip the two fields
# this proxy needs. Responses Lite accepts client-executed tool schemas only
# (core/src/tools/spec_plan.rs returns no hosted specs when it is on), so
# use_responses_lite must be false for Codex to declare web_search. The dump is
# compact JSON; textual replacement avoids PowerShell 5.1's slow JSON parser on
# the ~900 KB document.
function Get-BundledCatalogJson {
    $codex = Get-Command codex.cmd -ErrorAction SilentlyContinue
    if (-not $codex) { $codex = Get-Command codex.exe -ErrorAction SilentlyContinue }
    if (-not $codex) { $codex = Get-Command codex -ErrorAction SilentlyContinue }
    if (-not $codex) { return '' }

    $dump = "$ModelsPath.codex-dump"
    try {
        if (Test-Path -LiteralPath $dump) { Remove-Item -LiteralPath $dump -Force -ErrorAction SilentlyContinue }
        # cmd's redirection writes the child's UTF-8 bytes straight to disk.
        # Piping through PowerShell decodes the child output with the console
        # code page (GBK here) and mangles non-ASCII characters such as U+2026.
        $dumpLine = '"' + $codex.Source + '" debug models --bundled > "' + $dump + '" 2>nul'
        cmd.exe /c $dumpLine | Out-Null
        if (-not (Test-Path -LiteralPath $dump)) { return '' }
        $raw = Get-Content -LiteralPath $dump -Raw -Encoding UTF8
        if (-not $raw -or $raw.Length -lt 1000) { return '' }
        if ($raw -notmatch '"models"' -or $raw -notmatch '"slug"') { return '' }
        if ($raw -notmatch '"supports_search_tool"') { return '' }
        $raw = $raw -replace '"use_responses_lite":true', '"use_responses_lite":false'
        $raw = $raw -replace '"use_responses_lite": true', '"use_responses_lite": false'
        $raw = $raw -replace '"supports_search_tool":false', '"supports_search_tool":true'
        $raw = $raw -replace '"supports_search_tool": false', '"supports_search_tool": true'
        return $raw.Trim()
    } catch {
        return ''
    } finally {
        if (Test-Path -LiteralPath $dump) { Remove-Item -LiteralPath $dump -Force -ErrorAction SilentlyContinue }
    }
}

# Atomically write proxy429-models.json. Returns a short description of the
# source for the install report.
function Write-Proxy429Catalog {
    $json = Get-BundledCatalogJson
    if ($json) {
        $source = 'the installed Codex bundled catalog (use_responses_lite=false)'
    } else {
        $slugs = New-Object System.Collections.Generic.List[string]
        foreach ($s in $BUILTIN_MODELS) { if (-not $slugs.Contains($s)) { $slugs.Add($s) } }
        $entries = @()
        for ($i = 0; $i -lt $slugs.Count; $i++) { $entries += New-MinimalCatalogEntry $slugs[$i] ($i + 1) }
        # -Compress keeps the fallback byte-format close to the real Codex
        # dump (compact JSON); Windows PowerShell 5.1 otherwise pretty-prints
        # with two spaces after each colon.
        $json = [ordered]@{ models = $entries } | ConvertTo-Json -Depth 10 -Compress
        $source = 'the built-in fallback model list'
    }
    $tmp = "$ModelsPath.proxy429-tmp"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($tmp, $json.TrimEnd("`r", "`n") + "`n", $utf8NoBom)
    Move-Item -LiteralPath $tmp -Destination $ModelsPath -Force
    return $source
}



# The install rebuilds config.toml from scratch: a fresh Codex install plus
# this script's [model_providers.proxy429] wiring and the shared window
# settings. Only permission/trust settings survive ($KEEP_TOP_KEYS and
# Test-KeepSection below).
$KEEP_TOP_KEYS = @('approval_policy','approvals_reviewer','sandbox_mode',
                   'permission_profile')

# Top-level keys this rebuild owns and re-emits in its own fixed order; they
# are never reported as dropped.
$REBUILT_TOP_KEYS = @('model_provider','forced_login_method',
                      'model_context_window','model_auto_compact_token_limit',
                      'model_catalog_json')

function Test-KeepSection {
    param([string]$Name)
    foreach ($p in 'projects','windows','sandbox_workspace_write','permissions','permission_profiles') {
        if ($Name -eq $p -or $Name.StartsWith("$p.")) { return $true }
    }
    return $false
}

function Join-BriefList {
    param([string[]]$Items)
    if ($Items.Count -le 8) { return ($Items -join ', ') }
    return (($Items[0..7] -join ', ') + ", ... ($($Items.Count - 8) more)")
}

# Return the base_url of [model_providers.<PROVIDER_ID>] in File, or ''.
function Get-ProviderBaseUrl {
    param([string]$File)
    if (-not (Test-Path -LiteralPath $File)) { return '' }
    $raw = Get-Content -LiteralPath $File -Raw -Encoding UTF8
    if ($null -eq $raw) { $raw = '' }
    $raw = $raw -replace "`r`n", "`n"
    $raw = $raw.TrimEnd("`n")
    if ($raw -eq '') { return '' }
    $lines = $raw -split "`n"
    $script:Depth = 0
    $script:MlState = ''
    $inSec = $false
    foreach ($l in $lines) {
        if ($script:MlState -or $script:Depth -ne 0) { Update-ScanState $l; continue }
        $t = $l.Trim()
        if ($t.StartsWith('[')) {
            $h = $t
            $c2 = $h.IndexOf(']')
            if ($c2 -gt 0) { $h = $h.Substring(0, $c2 + 1) }
            $h = $h.TrimStart('[').TrimEnd(']').Trim().Replace('"','').Replace("'",'')
            $inSec = $h -eq "model_providers.$PROVIDER_ID"
            Update-ScanState $l
            continue
        }
        if ($inSec -and (Get-TomlKey $l) -eq 'base_url') {
            return (Strip-TomlComment (Get-TomlValue $t)).Trim('"').Trim("'")
        }
        Update-ScanState $l
    }
    return ''
}

# Build-KeepConfig Source BaseUrl: fills $script:KeepOut (the rebuilt
# config.toml lines) and $script:KeepReport (what was kept and what was
# dropped, one line per group).
function Build-KeepConfig {
    param([string]$Source, [string]$BaseUrl)
    $script:KeepOut = New-Object System.Collections.Generic.List[string]
    $script:KeepReport = New-Object System.Collections.Generic.List[string]
    $lines = @()
    if (Test-Path -LiteralPath $Source) {
        $raw = Get-Content -LiteralPath $Source -Raw -Encoding UTF8
        if ($null -eq $raw) { $raw = '' }
        $raw = $raw -replace "`r`n", "`n"
        $raw = $raw.TrimEnd("`n")
        if ($raw -ne '') { $lines = $raw -split "`n" }
    }
    $keptTop = New-Object System.Collections.Generic.List[string]
    $keptSec = New-Object System.Collections.Generic.List[string]
    $droppedTop = New-Object System.Collections.Generic.List[string]
    $droppedSecs = New-Object System.Collections.Generic.List[string]
    $nproj = 0; $nother = 0; $nrewritten = 0
    $inSec = $false; $capture = $false
    $script:Depth = 0
    $script:MlState = ''
    $i = 0
    while ($i -lt $lines.Count) {
        $line = $lines[$i]
        if ($script:MlState -or $script:Depth -ne 0) {
            if ($capture) { if ($inSec) { $keptSec.Add($line) } else { $keptTop.Add($line) } }
            Update-ScanState $line
            $i++; continue
        }
        $t = $line.Trim()
        if ($t.StartsWith('[')) {
            $h = $t
            $c2 = $h.IndexOf(']')
            if ($c2 -gt 0) { $h = $h.Substring(0, $c2 + 1) }
            $h = $h.TrimStart('[').TrimEnd(']').Trim().Replace('"','').Replace("'",'')
            $inSec = $true; $capture = $false
            if ($h -eq "model_providers.$PROVIDER_ID" -or $h -like "model_providers.$PROVIDER_ID.*") {
                $nrewritten++
            } elseif (Test-KeepSection $h) {
                $capture = $true
                # drop the source's trailing blank lines: this rebuild writes
                # its own single separator, so a rerun stays byte-identical
                while ($keptSec.Count -gt 0 -and $keptSec[$keptSec.Count-1] -eq '') { $keptSec.RemoveAt($keptSec.Count-1) }
                if ($keptSec.Count -gt 0) { $keptSec.Add('') }
                $keptSec.Add($line)
                if ($h -eq 'projects' -or $h -like 'projects.*') { $nproj++ } else { $nother++ }
            } else {
                if ($droppedSecs -notcontains $h) { $droppedSecs.Add($h) }
            }
            Update-ScanState $line
            $i++; continue
        }
        if ($inSec) {
            if ($capture) { $keptSec.Add($line) }
            Update-ScanState $line
            $i++; continue
        }
        $k = Get-TomlKey $line
        if ($k -eq '') { $capture = $false; Update-ScanState $line; $i++; continue }
        if ($REBUILT_TOP_KEYS -contains $k) { $nrewritten++; $capture = $false; Update-ScanState $line; $i++; continue }
        if ($KEEP_TOP_KEYS -contains $k) {
            $keptTop.Add($line); $capture = $true
            Update-ScanState $line
            $i++; continue
        }
        $capture = $false
        if ($droppedTop -notcontains $k) { $droppedTop.Add($k) }
        Update-ScanState $line
        $i++
    }
    while ($keptSec.Count -gt 0 -and $keptSec[$keptSec.Count-1] -eq '') { $keptSec.RemoveAt($keptSec.Count-1) }

    foreach ($l in $keptTop) { $script:KeepOut.Add($l) }
    $script:KeepOut.Add("model_provider = `"$PROVIDER_ID`"")
    $script:KeepOut.Add('forced_login_method = "api"')
    $script:KeepOut.Add("model_context_window = $($script:CtxWindow)")
    $script:KeepOut.Add("model_auto_compact_token_limit = $($script:AutoCompactLimit)")
    $script:KeepOut.Add("model_catalog_json = `"$CatalogValue`"")
    $script:KeepOut.Add('')
    $script:KeepOut.Add("[model_providers.$PROVIDER_ID]")
    $script:KeepOut.Add('name = "Proxy429 Local Proxy"')
    $script:KeepOut.Add("base_url = `"$BaseUrl`"")
    $script:KeepOut.Add('wire_api = "responses"')
    $script:KeepOut.Add("experimental_bearer_token = `"$BEARER_TOKEN`"")
    if ($keptSec.Count -gt 0) { $script:KeepOut.Add('') }
    foreach ($l in $keptSec) { $script:KeepOut.Add($l) }

    $topNames = @()
    foreach ($l in $keptTop) {
        $k2 = Get-TomlKey $l
        if ($k2 -and $topNames -notcontains $k2) { $topNames += $k2 }
    }
    $keptLine = 'Kept permission/trust settings: none'
    if ($keptTop.Count -gt 0 -or $keptSec.Count -gt 0) {
        $keptNames = if ($topNames.Count -gt 0) { $topNames -join ' ' } else { 'none' }
        $keptLine = "Kept permission/trust settings: $keptNames; [projects.*] trust sections: $nproj; other permission sections: $nother"
    }
    $dropLine = if ($droppedTop.Count -gt 0) { "Dropped top-level keys: $(Join-BriefList $droppedTop.ToArray())" } else { 'Dropped top-level keys: none' }
    $dropSecLine = if ($droppedSecs.Count -gt 0) { "Dropped sections: $(Join-BriefList $droppedSecs.ToArray())" } else { 'Dropped sections: none' }
    $script:KeepReport.Add("Rebuilt config.toml from scratch (fresh Codex install + this script's provider wiring)")
    $script:KeepReport.Add($keptLine)
    $script:KeepReport.Add($dropLine)
    $script:KeepReport.Add($dropSecLine)
    $script:KeepReport.Add("Context window: $($script:CtxWindow) tokens; auto-compact at $($script:CompactPercent)% (model_auto_compact_token_limit = $($script:AutoCompactLimit))")
    if ($nrewritten -gt 0) {
        $script:KeepReport.Add("Rewrote model_provider, the context-window keys and [model_providers.$PROVIDER_ID]")
    }
}

# Invoke-Proxy429Rebuild install|rerun: write the rebuilt config.toml and
# quarantine model catalogs. Mode install is the first install (the caller has
# already taken the pre-install backup and set $script:OrigExisted); mode rerun
# snapshots the current file to config.toml.prev first.
function Invoke-Proxy429Rebuild {
    param([string]$Mode)
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    $base = $script:BaseUrl
    if (-not $base) { $base = $BAKED_BASE_URL }
    if ($base) { $base = $base.TrimEnd('/') }
    if (-not $base) { $base = Get-ProviderBaseUrl $ConfigPath }
    if (-not $base -and (Test-Path -LiteralPath $Manifest)) {
        $mraw = Get-Content -LiteralPath $Manifest -Raw -Encoding UTF8
        if ($null -eq $mraw) { $mraw = '' }
        if ($mraw -match '(?m)^base_url=(.*)$') { $base = $Matches[1].Trim() }
    }
    if (-not $base) { $base = $DEFAULT_BASE_URL }
    if ($base -notmatch '^https?://') {
        Die 'base_url must start with http:// or https://; exiting (no files were modified).'
    }
    if ($base -match '"') { Die 'base_url must not contain double quotes.' }
    $script:BaseUrl = $base

    if ($Mode -eq 'rerun') {
        Write-Head 'Rebuilding config.toml (permissions kept; proxy wiring and window settings refreshed)'
        Write-Dim  'Only permission/trust settings and the proxy wiring survive; every model pin, catalog,'
        Write-Dim  'other provider and client-state section is dropped. Codex chooses its own model.'
    }

    Build-KeepConfig $ConfigPath $base

    if ($Mode -eq 'rerun') {
        $prevCopy = Join-Path $BackupDir 'config.toml.prev'
        Copy-Item -LiteralPath $ConfigPath -Destination "$prevCopy.tmp" -Force
        Move-Item -LiteralPath "$prevCopy.tmp" -Destination $prevCopy -Force
    }

    $TmpConfig = "$ConfigPath.proxy429-tmp"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($TmpConfig, (($script:KeepOut -join "`n") + "`n"), $utf8NoBom)

    # self-check: no duplicate top-level key, and the wiring is present
    $dup = @{}
    $inLeading = $true
    $script:Depth = 0; $script:MlState = ''
    foreach ($l in $script:KeepOut) {
        $t = $l.Trim()
        if (-not $script:MlState -and $script:Depth -eq 0 -and $t.StartsWith('[')) { $inLeading = $false }
        if ($inLeading) {
            $kk = Get-TomlKey $l
            if ($kk) {
                if ($dup.ContainsKey($kk)) {
                    Remove-Item -LiteralPath $TmpConfig -Force -ErrorAction SilentlyContinue
                    Die "The rebuilt config.toml contains a duplicate top-level key: $kk"
                }
                $dup[$kk] = $true
            }
        }
        Update-ScanState $l
    }
    if (-not $dup.ContainsKey('model_provider')) {
        Remove-Item -LiteralPath $TmpConfig -Force -ErrorAction SilentlyContinue
        Die 'The rebuilt config.toml is missing model_provider; aborted (the original file was not modified).'
    }
    Move-Item -LiteralPath $TmpConfig -Destination $ConfigPath -Force

    # The catalog is script-owned: every install/rerun rewrites it.
    # A file at this path left by a legacy keep install (manifest
    # catalog_value empty) or present on a first install belongs to the user,
    # so park it before writing ours; restore puts it back.
    $legacyOwned = $false
    if (Test-Path -LiteralPath $Manifest) {
        $mraw = Get-Content -LiteralPath $Manifest -Raw -Encoding UTF8
        if ($mraw -match '(?m)^catalog_value=.+$') { $legacyOwned = $true }
    }
    if (-not $legacyOwned -and (Test-Path -LiteralPath $ModelsPath)) {
        New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
        $parked = Join-Path $BackupDir "$CATALOG_FILENAME.user"
        if (Test-Path -LiteralPath $parked) {
            $later = 2
            while (Test-Path -LiteralPath "$parked.later$later") { $later++ }
            $parked = "$parked.later$later"
        }
        Move-Item -LiteralPath $ModelsPath -Destination $parked
        $script:KeepReport.Add("Moved the old catalog ($CATALOG_FILENAME) to $parked")
    }
    $catalogSource = Write-Proxy429Catalog
    $script:KeepReport.Add("Wrote $CATALOG_FILENAME from $catalogSource (hosted web_search enabled)")
    $movedUser = $false
    $userModels = Join-Path $CodexHomeDir 'models.json'
    $movedTo = ''
    if ($userModels -ne $ModelsPath -and (Test-Path -LiteralPath $userModels)) {
        New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
        # never overwrite the quarantined original: backup-proxy429\models.json is
        # the restore point, so a catalog that reappeared after an earlier install
        # is parked beside it instead of replacing it
        $movedTo = Join-Path $BackupDir 'models.json'
        if (Test-Path -LiteralPath $movedTo) {
            $srcHash = (Get-FileHash -LiteralPath $userModels -Algorithm SHA256).Hash
            $dstHash = (Get-FileHash -LiteralPath $movedTo -Algorithm SHA256).Hash
            if ($srcHash -eq $dstHash) {
                Remove-Item -LiteralPath $userModels -Force
            } else {
                $later = 2
                while (Test-Path -LiteralPath "$movedTo.later$later") { $later++ }
                $movedTo = "$movedTo.later$later"
                Move-Item -LiteralPath $userModels -Destination $movedTo
            }
        } else {
            Move-Item -LiteralPath $userModels -Destination $movedTo
        }
        $movedUser = $true
    }
    if ($movedUser) { $script:KeepReport.Add("Moved the old model catalog (models.json) to $movedTo") }

    if ($Mode -eq 'install') {
        $manifestLines = @(
            "script_version=$SCRIPT_VERSION"
            "installed_at=$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')"
            "original_config_existed=$(if ($script:OrigExisted) { 1 } else { 0 })"
            "model_slug=$KEEP_MODEL"
            "base_url=$($script:BaseUrl)"
            "catalog_value=$CatalogValue"
            "codex_home=$CodexHomeDir"
            '--- config.toml changes ---'
        ) + $script:KeepReport
        [System.IO.File]::WriteAllText($Manifest, (($manifestLines -join "`n") + "`n"), $utf8NoBom)
    } else {
        if (-not (Test-Path -LiteralPath $Manifest)) {
            [System.IO.File]::WriteAllText($Manifest, "model_slug=$KEEP_MODEL`n", $utf8NoBom)
        }
        Update-ManifestValue 'model_slug' $KEEP_MODEL
        Update-ManifestValue 'catalog_value' $CatalogValue
        Update-ManifestValue 'base_url' $script:BaseUrl
    }

    if ($Mode -eq 'install') {
        Write-Ok "Rebuilt $ConfigPath as a fresh Codex config (permissions kept, Proxy429 wiring written)"
    } else {
        Write-Ok "Rebuilt $ConfigPath as a fresh Codex config (permissions kept, Proxy429 wiring refreshed)"
    }
    Write-Head 'Changes to the existing config'
    foreach ($r in $script:KeepReport) { Write-Host "  - $r" }
    Write-Head 'Configuration written'
    Write-Host @"
  model_provider = "$PROVIDER_ID"
  forced_login_method = "api"
  model_context_window = $($script:CtxWindow)
  model_auto_compact_token_limit = $($script:AutoCompactLimit)
  model_catalog_json = "$CatalogValue"
  (no model pin: Codex chooses its own built-in model names; the catalog is a
   copy of Codex's own bundled catalog with use_responses_lite = false, which
   makes the native web_search tool available to the model)

  [model_providers.$PROVIDER_ID]
  base_url  = "$($script:BaseUrl)"
  wire_api  = "responses"
"@
    Ensure-NoProxyForLoopback $script:BaseUrl
    Write-Host ''
    Write-Ok 'Done.'
    Write-Host ''
    Write-Warn2 'Restart Codex for this to take effect - including the app-server daemon:'
    Write-Host '  codex app-server daemon restart'
    Write-Host '(a running Codex daemon keeps the old config in memory)'
    Write-Host ''
    Write-Host 'How to verify:'
    Write-Host '  - the Codex CLI starts normally and /model lists Codex''s own built-in models'
    Write-Host '  - the proxy web console Status tab shows an in-flight stream whose API column reads [translate]'
    Write-Host ''
    Write-Dim 'Chat history and sessions are untouched. The previous config is kept in'
    Write-Dim "  $BackupConfig (before the first install) and $(Join-Path $BackupDir 'config.toml.prev') (before each later re-run)."
    Write-Dim 'Run this script again and choose 1 to refresh this config, or 2 to restore the pre-install config.'
}

# ---------------------------------------------------------------- restore (action 2)

function Invoke-Proxy429Restore {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head 'Restore the pre-install Codex config (remove proxy429 settings)'
    if (-not (Test-Path -LiteralPath $BackupDir)) {
        Die "Backup directory not found:`n  $BackupDir`nNothing to restore - this script was probably never installed, or was already restored."
    }

    $hadConfig = $true
    if (Test-Path -LiteralPath $Manifest) {
        if ((Get-Content -LiteralPath $Manifest -Raw) -match 'original_config_existed=0') {
            $hadConfig = $false
        }
    }

    # Delete the catalog this script wrote. An older keep version recorded an
    # empty catalog_value and wrote none; its catalog (if any) belongs to the
    # user and must survive. Manifests without the line predate the field and
    # keep the historical delete behavior.
    $dropCatalog = $true
    if (Test-Path -LiteralPath $Manifest) {
        if ((Get-Content -LiteralPath $Manifest -Raw) -match '(?m)^catalog_value=\s*$') {
            $dropCatalog = $false
        }
    }

    $n = 1
    Write-Host ''
    Write-Host 'The following will be performed:'
    if ($hadConfig) {
        if (-not (Test-Path -LiteralPath $BackupConfig)) {
            Die "Backup is corrupt: missing $BackupConfig"
        }
        Write-Host "  $n. Delete current $ConfigPath"; $n++
        Write-Host '     (changes made to this file after installation will be lost)' -ForegroundColor Yellow
        Write-Host "  $n. Restore config.toml from backup"; $n++
    } else {
        Write-Host "  $n. Delete $ConfigPath"; $n++
        Write-Dim  '     (this file did not exist before installation)'
    }
    if ($dropCatalog) {
        Write-Host "  $n. Delete $ModelsPath"; $n++
    } else {
        Write-Host "  $n. Leave $ModelsPath untouched"; $n++
        Write-Dim  '     (an older keep install wrote no catalog, so this file belongs to the user)'
    }
    $restoreParkedCatalog = $false
    $parkedCatalog = Join-Path $BackupDir "$CATALOG_FILENAME.user"
    if (Test-Path -LiteralPath $parkedCatalog) { $restoreParkedCatalog = $true }
    if ($restoreParkedCatalog) {
        Write-Host "  $n. Restore $CATALOG_FILENAME"; $n++
        Write-Dim  "     (the install parked the user's file in $parkedCatalog)"
    }
    $restoreUserModels = $false
    $userModels = Join-Path $CodexHomeDir 'models.json'
    if (Test-Path -LiteralPath (Join-Path $BackupDir 'models.json')) {
        $restoreUserModels = $true
        Write-Host "  $n. Restore models.json"; $n++
        Write-Dim  "     (moved aside by the install/rerun: $BackupDir\models.json -> $userModels)"
    }
    Write-Host "  $n. Delete backup directory $BackupDir"
    Write-Host ''

    $ans = Read-Host 'Proceed with restore? Type y to continue, anything else to cancel'
    if ($ans -notin @('y','Y','yes','YES')) {
        Write-Host 'Cancelled; no files were modified.'
        return
    }

    if ($dropCatalog) {
        if (Test-Path -LiteralPath $ModelsPath) { Remove-Item -LiteralPath $ModelsPath -Force }
    }

    if ($hadConfig) {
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
    if ($dropCatalog) {
        Write-Ok "$CATALOG_FILENAME deleted"
    } else {
        Write-Ok "$CATALOG_FILENAME left untouched (an older keep install wrote no catalog; this file belongs to the user)"
    }
    if ($restoreParkedCatalog) {
        Move-Item -LiteralPath $parkedCatalog -Destination $ModelsPath -Force
        Write-Ok "$CATALOG_FILENAME restored (the install had parked the user's file)"
    }
    if ($restoreUserModels) {
        Move-Item -LiteralPath (Join-Path $BackupDir 'models.json') -Destination $userModels -Force
        Write-Ok 'models.json restored (the install had moved it aside)'
    }

    Remove-Item -LiteralPath $BackupDir -Recurse -Force
    Write-Ok 'backup directory cleaned up'
    Write-Host ''
    Write-Ok 'Restore complete; Codex config is back to its pre-install state.'
    Write-Host ''
    Write-Warn2 'Restart Codex for this to take effect (config.toml is only read at startup)'
}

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

# Strip a TOML inline comment: the first '#' outside a quoted string ends the
# value, e.g. `"http://x" # laptop`.
function Strip-TomlComment {
    param([string]$Value)
    $out = New-Object System.Text.StringBuilder
    $instr = ''
    $i = 0
    while ($i -lt $Value.Length) {
        $ch = $Value[$i]
        if ($instr) {
            [void]$out.Append($ch)
            if ($instr -eq '"' -and $ch -eq '\') {
                $i++
                if ($i -lt $Value.Length) { [void]$out.Append($Value[$i]) }
            } elseif ($ch -eq [char]$instr) {
                $instr = ''
            }
        } else {
            if ($ch -eq '"' -or $ch -eq "'") { $instr = [string]$ch; [void]$out.Append($ch) }
            elseif ($ch -eq '#') { break }
            else { [void]$out.Append($ch) }
        }
        $i++
    }
    return $out.ToString().Trim()
}

# ---------------------------------------------------------------- system proxy check

# Codex's HTTP stack honors the Windows "Internet Options" system proxy but
# ignores its ProxyOverride exception list (verified on desktop 0.150 / CLI
# 0.151): with the system proxy on, a base_url pointing at 127.0.0.1 gets sent
# to the proxy server, where nothing listens on that machine's loopback
# -> unexpected status 503 Service Unavailable (and the proxy sees no request).
# The only bypass that actually works is the NO_PROXY environment variable
# (same for codex.exe and the desktop app).
function Ensure-NoProxyForLoopback {
    param([string]$Url)

    if ($env:PROXY429_SKIP_PROXY_FIX -eq '1') { return }   # escape hatch for automated tests
    if ($Url -notmatch '^https?://(127\.|localhost|\[::1\])') { return }

    $proxyEnable = 0
    $proxyServer = ''
    $ie = Get-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings' -ErrorAction SilentlyContinue
    if ($ie) {
        if ($ie.PSObject.Properties['ProxyEnable']) { $proxyEnable = [int]$ie.ProxyEnable }
        if ($ie.PSObject.Properties['ProxyServer']) { $proxyServer = [string]$ie.ProxyServer }
    }
    if ($proxyEnable -ne 1 -or -not $proxyServer) { return }

    foreach ($scope in 'Process', 'User', 'Machine') {
        $v = [Environment]::GetEnvironmentVariable('NO_PROXY', $scope)
        if (-not $v) { continue }
        $entries = @($v -split ',' | ForEach-Object { $_.Trim() })
        if ($entries -contains '127.0.0.1' -or $entries -contains '*') {
            Write-Ok "NO_PROXY ($scope scope) already contains 127.0.0.1; the system proxy will not intercept this proxy"
            return
        }
    }

    Write-Warn2 "System proxy is enabled ($proxyServer)"
    Write-Dim  'Codex follows the system proxy and ignores its exception list, so requests to 127.0.0.1 would be sent to the proxy server and fail with 503.'
    $cur = [Environment]::GetEnvironmentVariable('NO_PROXY', 'User')
    $add = 'localhost,127.0.0.1,::1'
    $new = if ($cur) { $cur.TrimEnd(',') + ',' + $add } else { $add }
    [Environment]::SetEnvironmentVariable('NO_PROXY', $new, 'User')
    Write-Ok "Appended user-level NO_PROXY = $new"
    Write-Dim  '(only loopback bypasses the system proxy; other traffic is unaffected. To undo: System Properties -> Environment Variables, delete NO_PROXY)'

    # broadcast WM_SETTINGCHANGE (same effect as setx) so Codex started afterwards picks up the new variable
    try {
        if (-not ('Win32.P429Native' -as [type])) {
            Add-Type -Namespace Win32 -Name P429Native -MemberDefinition '[DllImport("user32.dll", CharSet=CharSet.Auto)] public static extern System.IntPtr SendMessageTimeout(System.IntPtr hWnd, uint Msg, System.UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out System.UIntPtr lpdwResult);'
        }
        $r = [System.UIntPtr]::Zero
        [void][Win32.P429Native]::SendMessageTimeout([System.IntPtr]0xffff, 0x1A, [System.UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$r)
    } catch {
        Write-Dim 'Failed to broadcast the environment change (the setting itself is already in effect; signing out and back in will definitely apply it)'
    }
    Write-Warn2 'If Codex still returns 503 after a restart, sign out of Windows and back in, then try again'
}

# ---------------------------------------------------------------- install (first run)

function Invoke-Proxy429Install {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head 'First-time installation (fresh Codex config + Proxy429 wiring)'

    # ---- interactive input: proxy address (the real upstream key lives in the proxy config; not needed here)

    if ($BAKED_BASE_URL -ne '') {
        # web-console variant: the address is baked in for the current config; skip the prompt
        $script:BaseUrl = $BAKED_BASE_URL
    } else {
        Write-Host ''
        Write-Dim "Address of the proxy Responses listener (responses_listen in the proxy config; the template defaults to 127.0.0.1:8081)"
        $script:BaseUrl = ''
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

    # ---- backup

    New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null

    $OrigExisted = Test-Path -LiteralPath $ConfigPath
    $script:OrigExisted = $OrigExisted
    if ($OrigExisted) {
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

    Invoke-Proxy429Rebuild 'install'
}

# ---------------------------------------------------------------- menu + preflight

function Invoke-Proxy429Main {
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest

    Write-Head "Codex <-> Proxy429 one-click setup  v$SCRIPT_VERSION"
    Write-Dim  "Codex directory: $CodexHomeDir"

    # The .codex directory is the only hard prerequisite (every file we touch
    # lives in it); no client heuristics - any client creates this directory on first run
    if (-not (Test-Path -LiteralPath $CodexHomeDir)) {
        Die @"
Codex config directory not found:
  $CodexHomeDir
Please install and run Codex CLI / the ChatGPT desktop app / the VS Code Codex
extension once (the first run creates this directory), or set the CODEX_HOME
environment variable and retry:
  - Codex CLI:           npm install -g @openai/codex
  - ChatGPT desktop app: https://chatgpt.com/download
"@
    }

    if ($BAKED_ACTION -eq 'restore') {
        # web-console variant (restore): skip the menu and go straight to restore
        Invoke-Proxy429Restore
        return
    }

    Resolve-WindowSettings

    $hasBackup = Test-Path -LiteralPath $BackupDir
    if ($BAKED_BASE_URL -eq '' -and $hasBackup) {
        Write-Host ''
        Write-Host 'Choose an action:'
        Write-Host '  1. Write the proxy config (Codex keeps its built-in model names)'
        Write-Host '  2. Restore the pre-install state'
        Write-Host ''

        $choice = ''
        $attempt = 0
        while ($true) {
            try {
                $choice = "$(Read-Host 'Enter 1 / 2 [1]')".Trim()
            } catch {
                Die 'Cannot read input (non-interactive environment); exiting (no files were modified).'
            }
            if ($choice -eq '') { $choice = '1' }
            if ($choice -eq '1' -or $choice -eq '2') { break }
            $attempt++
            if ($attempt -ge 3) { Die 'Invalid choice; exiting (no files were modified).' }
            Write-Warn2 'Invalid input; please enter 1 or 2.'
        }
        if ($choice -eq '2') {
            Invoke-Proxy429Restore
            return
        }
    }

    if ($hasBackup) {
        # backup exists -> this script installed before. Verify the files look
        # as expected first, then refresh; on any mismatch, abort and touch nothing.
        $problems = @()
        if (-not (Test-Path -LiteralPath $ConfigPath)) {
            $problems += "  - missing $ConfigPath"
        } else {
            $configRaw = Get-Content -LiteralPath $ConfigPath -Raw -Encoding UTF8
            if ($configRaw -notmatch "(?m)^\[model_providers\.$PROVIDER_ID\]") {
                $problems += "  - $ConfigPath is missing [model_providers.$PROVIDER_ID]"
            }
        }

        if ($problems.Count -gt 0) {
            Die @"
The backup directory $BackupDir exists,
but the current configuration does not match what this script expects:
$($problems -join "`n")

To avoid damaging your files and the backup, this run was aborted; nothing was modified.

Suggested fixes (either one):
  a) re-run this script and choose 2 to restore the pre-install config, then re-run and choose 1 to install;
  b) inspect and delete the abnormal files listed above yourself (and delete
     $BackupDir as well if you are sure the backup is useless), then re-run this script.
"@
        }

        Invoke-Proxy429Rebuild 'rerun'
        return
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
