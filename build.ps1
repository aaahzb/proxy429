param(
    [switch]$Tray,
    [switch]$NoTray,
    [switch]$Check
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$cargoBin = Join-Path $HOME ".cargo\bin"
if (Test-Path $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "cargo not found; install Rust MSVC toolchain or add %USERPROFILE%\.cargo\bin to PATH"
    exit 1
}

$version = $null
if (Get-Command git -ErrorAction SilentlyContinue) {
    # Windows PowerShell 5.1 turns native stderr into a terminating error under EAP=Stop
    # (e.g. `git describe` on an untagged HEAD), so relax it around the probe.
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $tag = (git describe --exact-match --tags HEAD 2>$null)
    $tagExit = $LASTEXITCODE
    $hash = (git rev-parse --short HEAD 2>$null)
    $hashExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($tagExit -eq 0 -and $tag) {
        $version = "release $tag"
    } elseif ($hashExit -eq 0 -and $hash) {
        $version = "beta $hash-" + (Get-Date -Format "HHmm")
    }
}
if (-not $version) { $version = "dev" }

$env:PROXY429_VERSION = $version
New-Item -ItemType Directory -Force -Path release | Out-Null

# Match the Go build (-H=windowsgui + systray): the default release is a windowless tray app.
# -NoTray builds the headless console variant instead; -Tray is accepted for backwards compatibility.
$trayBuild = -not $NoTray
if ($trayBuild) { $env:P429_GUI_SUBSYSTEM = "1" } else { $env:P429_GUI_SUBSYSTEM = "0" }

$proxyArgs = @("build", "--release", "--locked", "-p", "p429-proxy", "--bin", "proxy429")
if ($trayBuild) { $proxyArgs += @("--features", "tray") }
& cargo @proxyArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release --locked -p p429-mock429 --bin mock429
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release --locked -p p429-docgen --bin docgen
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Copy-Item -Force target\release\proxy429.exe release\proxy429.exe
Copy-Item -Force target\release\mock429.exe release\mock429.exe
Copy-Item -Force target\release\docgen.exe release\docgen.exe
if (Test-Path docs\usage.md) { Copy-Item -Force docs\usage.md release\usage.md }
elseif (Test-Path assets\docs\usage.md) { Copy-Item -Force assets\docs\usage.md release\usage.md }
if (Test-Path assets\config.example.json) { Copy-Item -Force assets\config.example.json release\config.example.json }

& release\docgen.exe -check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ($Check) {
    & release\proxy429.exe --version | Out-Null
}
Write-Output "BUILD_OK version=$version platform=windows/x86_64 -> release/proxy429.exe"
