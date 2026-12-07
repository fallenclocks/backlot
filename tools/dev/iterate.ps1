param(
    [string]$GameRoot = "C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2",
    [switch]$Release,
    [switch]$SkipBuild,
    [switch]$SkipDeploy,
    [switch]$IncludePocs,
    [switch]$Offline
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$ProfileName = if ($Release) { "release" } else { "dev-fast" }
$OutDir = Join-Path $RepoRoot "target\$ProfileName"

if (-not $SkipBuild) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Write-Host "[iterate] Building ($ProfileName)..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        $args = @("build", "--profile", $ProfileName, "-p", "backlot-asi", "-p", "backlot-core", "-p", "backlot-loader", "-p", "backlot-cli")
        if ($Offline) { $args += "--offline" }
        & cargo @args
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    $sw.Stop()
    Write-Host ("[iterate] Build completed in {0:n1}s" -f $sw.Elapsed.TotalSeconds) -ForegroundColor Green
}

if (-not $SkipDeploy) {
    $running = Get-Process -Name "RDR2" -ErrorAction SilentlyContinue
    if ($running) {
        Write-Host "[iterate] RDR2.exe is running (PID=$($running[0].Id)); skipping locked DLL overwrite." -ForegroundColor Yellow
        if ($IncludePocs) {
            $PocRoot = Join-Path $RepoRoot "showcase\phase1-pocs"
            $BacklotDir = Join-Path $GameRoot "Backlot"
            foreach ($p in @("freecam\plugins\freecam", "floss-emote\plugins\floss-emote", "gameplay-sandbox\plugins\gameplay-sandbox", "tonic-care\plugins\tonic-care", "corridor-qa\plugins\corridor-qa")) {
                Copy-Item (Join-Path $PocRoot $p) (Join-Path $BacklotDir "plugins") -Recurse -Force
            }
            Write-Host "[iterate] Updated PoC Lua plugins live; triggering IPC reload..." -ForegroundColor Cyan
            $cli = Join-Path $OutDir "backlot-cli.exe"
            if (Test-Path $cli) {
                & $cli live reload
            }
        }
    } else {
        $deployArgs = @("-ExecutionPolicy", "Bypass", "-File", (Join-Path $PSScriptRoot "deploy-windows.ps1"), "-GameRoot", $GameRoot, "-Profile", $ProfileName)
        if ($IncludePocs) { $deployArgs += "-IncludePocs" }
        & powershell @deployArgs
        if ($LASTEXITCODE -ne 0) { throw "deploy-windows.ps1 failed" }
    }
}
