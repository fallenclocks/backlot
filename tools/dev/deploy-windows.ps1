param(
    [Parameter(Mandatory = $true)]
    [string]$GameRoot,
    [ValidateSet("release", "dev-fast", "dev")]
    [string]$Profile = "release",
    [switch]$Build,
    [switch]$NoLoader,
    [switch]$IncludePocs
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")

if ($Build) {
    Write-Host "[backlot-deploy] Building binaries (profile=$Profile)..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        if ($Profile -eq "release") {
            cargo build --release -p backlot-asi -p backlot-core -p backlot-loader -p backlot-cli
        } elseif ($Profile -eq "dev-fast") {
            cargo build --profile dev-fast -p backlot-asi -p backlot-core -p backlot-loader -p backlot-cli
        } else {
            cargo build -p backlot-asi -p backlot-core -p backlot-loader -p backlot-cli
        }
    } finally {
        Pop-Location
    }
}

$OutSubdir = if ($Profile -eq "dev") { "debug" } else { $Profile }
$ReleaseDir = Join-Path $RepoRoot "target\$OutSubdir"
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

$CoreSrc = Join-Path $ReleaseDir "backlot_core.dll"
if (-not (Test-Path $CoreSrc)) {
    throw "Missing $CoreSrc. Run with -Build or build backlot-core first."
}
Copy-Item $CoreSrc (Join-Path $BacklotDir "BacklotCore.dll") -Force
Write-Host "[backlot-deploy] Installed Backlot\BacklotCore.dll" -ForegroundColor Green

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

if ($IncludePocs) {
    $PocRoot = Join-Path $RepoRoot "showcase\phase1-pocs"
    foreach ($packSrc in @(
        "freecam\packs\backlot.poc.freecam",
        "floss-emote\packs\backlot.poc.floss",
        "tonic-care\packs\backlot.poc.tonic-care",
        "corridor-qa\packs\backlot.poc.corridor-qa",
        "custom-body-qa\packs\backlot.poc.custom-body-qa"
    )) {
        $full = Join-Path $PocRoot $packSrc
        if (Test-Path $full) {
            Copy-Item $full (Join-Path $BacklotDir "packs") -Recurse -Force
        }
    }
    foreach ($pluginSrc in @(
        "freecam\plugins\freecam",
        "floss-emote\plugins\floss-emote",
        "gameplay-sandbox\plugins\gameplay-sandbox",
        "tonic-care\plugins\tonic-care",
        "corridor-qa\plugins\corridor-qa"
    )) {
        $full = Join-Path $PocRoot $pluginSrc
        if (Test-Path $full) {
            Copy-Item $full (Join-Path $BacklotDir "plugins") -Recurse -Force
        }
    }
    Write-Host "[backlot-deploy] Synced Phase 1 PoC packs & plugins" -ForegroundColor Green
}

$CliSrc = Join-Path $ReleaseDir "backlot-cli.exe"
if (Test-Path $CliSrc) {
    Write-Host ""
    Write-Host "Next: launch Story Mode, then run diagnostics with:" -ForegroundColor Yellow
    Write-Host "  `"$CliSrc`" doctor --game-root `"$GameRoot`" --format json"
}
