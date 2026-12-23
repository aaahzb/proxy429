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

$targetDir = $env:CARGO_TARGET_DIR
if (-not $targetDir) {
    $targetDir = Join-Path $PSScriptRoot "target"
} elseif (-not [System.IO.Path]::IsPathRooted($targetDir)) {
    $targetDir = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot $targetDir))
}
$env:CARGO_TARGET_DIR = $targetDir

$version = $null
if (Get-Command git -ErrorAction SilentlyContinue) {
    # Windows PowerShell 5.1 turns native stderr into a terminating error under EAP=Stop.
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $tag = (git describe --exact-match --tags --match "v*" HEAD 2>$null)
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

if ($Tray -and $NoTray) {
    [Console]::Error.WriteLine("cannot combine -Tray and -NoTray")
    exit 2
}
$trayBuild = $Tray -or (-not $NoTray)
if ($trayBuild) { $env:P429_GUI_SUBSYSTEM = "1" } else { $env:P429_GUI_SUBSYSTEM = "0" }

$proxyArgs = @("build", "--release", "--locked", "-p", "p429-proxy", "--bin", "proxy429")
if ($trayBuild) { $proxyArgs += @("--features", "tray") }
& cargo @proxyArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release --locked -p p429-mock429 --bin mock429
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo build --release --locked -p p429-docgen --bin docgen
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Copy-Item -Force (Join-Path $targetDir "release\proxy429.exe") "release\proxy429.exe"
Copy-Item -Force (Join-Path $targetDir "release\mock429.exe") "release\mock429.exe"
Copy-Item -Force (Join-Path $targetDir "release\docgen.exe") "release\docgen.exe"
Copy-Item -Force "docs\usage.md" "release\usage.md"
Copy-Item -Force "assets\config.example.json" "release\config.example.json"

& release\docgen.exe -check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

if ($Check) {
    $got = (& release\proxy429.exe --version | Out-String).Trim()
    if ($got -ne "proxy429 $version") {
        Write-Error "version mismatch from release\proxy429.exe: got [$got], want [proxy429 $version]"
        exit 1
    }
}
Write-Output "BUILD_OK version=$version platform=windows/x86_64 -> release/proxy429.exe"
