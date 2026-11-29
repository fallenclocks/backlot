param(
    [Parameter(Mandatory = $true)]
    [string]$GameRoot,
    [switch]$Build,
    [switch]$NoLoader
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")

if ($Build) {
    Write-Host "[backlot-deploy] Building release binaries..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        cargo build --release -p backlot-asi -p backlot-loader -p backlot-cli
    } finally {
        Pop-Location
    }
}

$ReleaseDir = Join-Path $RepoRoot "target\release"
$BacklotDir = Join-Path $GameRoot "Backlot"
New-Item -ItemType Directory -Force -Path $BacklotDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $BacklotDir "packs") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $BacklotDir "plugins") | Out-Null

$AsiSrc = Join-Path $ReleaseDir "backlot_asi.dll"
if (-not (Test-Path $AsiSrc)) {
    throw "Missing $AsiSrc. Run with -Build or build backlot-asi first."
}
Copy-Item $AsiSrc (Join-Path $BacklotDir "Backlot.asi") -Force
Write-Host "[backlot-deploy] Installed Backlot\Backlot.asi" -ForegroundColor Green

if (-not $NoLoader) {
    $LoaderSrc = Join-Path $ReleaseDir "backlot_loader.dll"
    if (Test-Path $LoaderSrc) {
        Copy-Item $LoaderSrc (Join-Path $GameRoot "version.dll") -Force
        Write-Host "[backlot-deploy] Installed version.dll" -ForegroundColor Green
    }
    $LoaderToml = Join-Path $GameRoot "BacklotLoader.toml"
    if (-not (Test-Path $LoaderToml)) {
        @"
enabled = true
asi_dirs = [".", "Backlot", "scripts"]
require_single_player_gate = true
log_file = "BacklotLoader.log"
"@ | Set-Content -Path $LoaderToml -Encoding UTF8
        Write-Host "[backlot-deploy] Created default BacklotLoader.toml" -ForegroundColor Green
    }
}

$CliSrc = Join-Path $ReleaseDir "backlot-cli.exe"
if (Test-Path $CliSrc) {
    Write-Host ""
    Write-Host "Next: launch Story Mode, then run diagnostics with:" -ForegroundColor Yellow
    Write-Host "  `"$CliSrc`" doctor --game-root `"$GameRoot`" --format json"
}
