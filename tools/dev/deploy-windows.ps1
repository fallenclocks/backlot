param(
    [string]$GameRoot = "",
    [string]$VortexStagingDir = "",
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [switch]$Build,
    [switch]$NoLoader,
    [switch]$WithMenu,
    [switch]$WithShowcase,
    [switch]$PackageFomod
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $CargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if (Test-Path (Join-Path $CargoBin "cargo.exe")) {
        $env:PATH = "$CargoBin;$env:PATH"
    }
}

if ([string]::IsNullOrWhiteSpace($GameRoot) -and [string]::IsNullOrWhiteSpace($VortexStagingDir) -and -not $PackageFomod) {
    $DefaultRdr2 = "C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2"
    if (Test-Path $DefaultRdr2) {
        $GameRoot = $DefaultRdr2
        Write-Host "[backlot-deploy] Auto-detected RDR2 at $GameRoot" -ForegroundColor DarkCyan
    } else {
        throw "Specify -GameRoot <GAME_DIR>, -VortexStagingDir <STAGING_DIR>, or -PackageFomod."
    }
}

$Packages = @("backlot-asi", "backlot-loader", "backlot-cli")
if ($WithMenu -or $PackageFomod) {
    $Packages += "backlot-menu-asi"
}

if ($Build) {
    $CargoArgs = @("build")
    if ($Profile -eq "release") {
        $CargoArgs += "--release"
    }
    foreach ($pkg in $Packages) {
        $CargoArgs += @("-p", $pkg)
    }
    Write-Host "[backlot-deploy] Running: cargo $($CargoArgs -join ' ')" -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        & cargo @CargoArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

$BinDir = Join-Path $RepoRoot "target\$Profile"
$CliSrc = Join-Path $BinDir "backlot-cli.exe"

if ($PackageFomod) {
    if ($Profile -ne "release") {
        Write-Warning "[backlot-deploy] backlot-cli package reads target\release; pass -Profile release -Build for fresh FOMOD binaries."
    }
    $OutModular = Join-Path $RepoRoot "dist\modular"
    $FomodZip = Join-Path $RepoRoot "dist\Backlot-AllInOne-FOMOD.zip"
    Push-Location $RepoRoot
    try {
        & $CliSrc package --out $OutModular --format json
        if ($LASTEXITCODE -ne 0) {
            throw "backlot-cli package failed with exit code $LASTEXITCODE"
        }
        Compress-Archive -Path (Join-Path $OutModular "Backlot-AllInOne-FOMOD\*") -DestinationPath $FomodZip -Force
        Write-Host "[backlot-deploy] Built local FOMOD archive: $FomodZip" -ForegroundColor Green
    } finally {
        Pop-Location
    }
    if ([string]::IsNullOrWhiteSpace($GameRoot) -and [string]::IsNullOrWhiteSpace($VortexStagingDir)) {
        return
    }
}

$TargetRoot = if (-not [string]::IsNullOrWhiteSpace($VortexStagingDir)) {
    $VortexStagingDir
} else {
    $GameRoot
}

$RunningGames = Get-Process -Name RDR2, PlayRDR2, GTA6 -ErrorAction SilentlyContinue
if ($RunningGames) {
    $Names = ($RunningGames | Select-Object -ExpandProperty ProcessName -Unique) -join ", "
    throw "Cannot deploy while game/launcher is running ($Names). Quit the game first so Windows releases version.dll and Backlot.asi."
}

if ([string]::IsNullOrWhiteSpace($VortexStagingDir) -and (Test-Path (Join-Path $TargetRoot "Backlot\__folder_managed_by_vortex"))) {
    Write-Warning "[backlot-deploy] This game folder is currently managed by Vortex hardlinks."
    Write-Warning "[backlot-deploy] For cleanest local iteration, disable Backlot in Vortex (one click) OR pass -VortexStagingDir to update Vortex's staging folder instead."
}

$BacklotDir = Join-Path $TargetRoot "Backlot"
New-Item -ItemType Directory -Force -Path $BacklotDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $BacklotDir "packs") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $BacklotDir "plugins") | Out-Null

$AsiSrc = Join-Path $BinDir "backlot_asi.dll"
if (-not (Test-Path $AsiSrc)) {
    throw "Missing $AsiSrc. Run with -Build or build backlot-asi ($Profile) first."
}
Copy-Item $AsiSrc (Join-Path $BacklotDir "Backlot.asi") -Force
Write-Host "[backlot-deploy] Installed Backlot\Backlot.asi ($Profile)" -ForegroundColor Green

if ($WithMenu) {
    $MenuSrc = Join-Path $BinDir "backlot_menu_asi.dll"
    if (-not (Test-Path $MenuSrc)) {
        throw "Missing $MenuSrc. Run with -Build -WithMenu first."
    }
    Copy-Item $MenuSrc (Join-Path $BacklotDir "BacklotMenu.asi") -Force
    Write-Host "[backlot-deploy] Installed Backlot\BacklotMenu.asi ($Profile)" -ForegroundColor Green
}

if (-not $NoLoader) {
    $LoaderSrc = Join-Path $BinDir "backlot_loader.dll"
    if (-not (Test-Path $LoaderSrc)) {
        throw "Missing $LoaderSrc. Run with -Build first."
    }
    Copy-Item $LoaderSrc (Join-Path $TargetRoot "version.dll") -Force
    Write-Host "[backlot-deploy] Installed version.dll ($Profile)" -ForegroundColor Green

    $LoaderToml = Join-Path $TargetRoot "BacklotLoader.toml"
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

if ($WithShowcase) {
    $ShowcasePacks = Join-Path $RepoRoot "showcase\living-world\packs"
    $ShowcasePlugins = Join-Path $RepoRoot "showcase\living-world\plugins"
    Copy-Item (Join-Path $ShowcasePacks "*") (Join-Path $BacklotDir "packs") -Recurse -Force
    Copy-Item (Join-Path $ShowcasePlugins "*") (Join-Path $BacklotDir "plugins") -Recurse -Force
    Write-Host "[backlot-deploy] Synced showcase/living-world packs & plugins" -ForegroundColor Green
}

Write-Host ""
if (-not [string]::IsNullOrWhiteSpace($VortexStagingDir)) {
    Write-Host "Updated Vortex staging folder: $VortexStagingDir" -ForegroundColor Yellow
    Write-Host "Next: Click 'Deploy Mods' in Vortex, launch Story Mode, then run diagnostics." -ForegroundColor Yellow
} else {
    Write-Host "Deployed directly to: $TargetRoot" -ForegroundColor Yellow
    Write-Host "Next: Launch Story Mode, then inspect live status / logs:" -ForegroundColor Yellow
}

if (Test-Path $CliSrc) {
    $DiagRoot = if (-not [string]::IsNullOrWhiteSpace($GameRoot)) { $GameRoot } else { "<GAME_DIR>" }
    Write-Host "  `"$CliSrc`" doctor --game-root `"$DiagRoot`""
    Write-Host "  `"$CliSrc`" studio --packs-dir `"$RepoRoot\showcase\living-world\packs`""
}
