<#
.SYNOPSIS
    Compiles Backlot HLSL shaders to both DirectX 12 DXIL and Vulkan 1.3 SPIR-V via DXC.

.DESCRIPTION
    Auto-discovers dxc.exe across explicit -DxcPath, PATH, Vulkan SDK, local Backlot DXC cache
    (%LOCALAPPDATA%\backlot\tools\dxc), and Windows 10/11 SDK kits. Prefers a SPIR-V-capable
    DXC build (official DirectXShaderCompiler or Vulkan SDK) so a single source `.hlsl` emits
    both DXIL (DXBC container) and SPIR-V 1.3 (`0x07230203`) with zero warnings (-WX).

    If only Windows Kits DXC is installed (which Microsoft ships without SPIR-V CodeGen),
    pass -DownloadDxc to fetch the official Microsoft DirectXShaderCompiler release into
    %LOCALAPPDATA%\backlot\tools\dxc, or install the Vulkan SDK.

.PARAMETER DxcPath
    Optional explicit path to dxc.exe.

.PARAMETER ShaderDir
    Directory containing HLSL source files. Defaults to `crates/backlot-native/shaders`.

.PARAMETER OutDir
    Output directory for compiled shader binaries. Defaults to `<ShaderDir>/compiled`.

.PARAMETER DownloadDxc
    When set, downloads the latest official Microsoft DirectXShaderCompiler release (with
    both DXIL signing via dxil.dll and SPIR-V codegen enabled) into
    %LOCALAPPDATA%\backlot\tools\dxc if no SPIR-V-capable dxc.exe is found.

.PARAMETER Target
    Which shader target(s) to compile: 'All' (default), 'Tier2Deform', or 'Overlay'.
#>
[CmdletBinding()]
param(
    [string]$DxcPath = "",
    [string]$ShaderDir = "",
    [string]$OutDir = "",
    [switch]$DownloadDxc,
    [ValidateSet("All", "Tier2Deform", "Overlay")]
    [string]$Target = "All"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if ([string]::IsNullOrWhiteSpace($ShaderDir)) {
    $ShaderDir = Join-Path $RepoRoot "crates\backlot-native\shaders"
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $ShaderDir "compiled"
}

function Test-DxcSupportsSpirv {
    param([string]$ExePath)

    $tmpHlsl = Join-Path ([System.IO.Path]::GetTempPath()) "backlot_dxc_probe.hlsl"
    $tmpSpv  = Join-Path ([System.IO.Path]::GetTempPath()) "backlot_dxc_probe.spv"
    $prevErrPref = $ErrorActionPreference
    try {
        $ErrorActionPreference = "Continue"
        Set-Content -LiteralPath $tmpHlsl -Value "[numthreads(1,1,1)] void CSMain() {}" -Encoding Ascii
        $null = & $ExePath "-spirv" "-fspv-target-env=vulkan1.3" "-T" "cs_6_0" "-E" "CSMain" "-Fo" $tmpSpv $tmpHlsl 2>&1
        return ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $tmpSpv))
    }
    finally {
        $ErrorActionPreference = $prevErrPref
        Remove-Item -LiteralPath $tmpHlsl, $tmpSpv -ErrorAction SilentlyContinue
    }
}

function Install-OfficialDxc {
    $cacheDir = Join-Path $env:LOCALAPPDATA "backlot\tools\dxc"
    $exePath  = Join-Path $cacheDir "bin\x64\dxc.exe"
    if (Test-Path -LiteralPath $exePath) {
        return $exePath
    }
    Write-Host "[DXC] Fetching latest official Microsoft DirectXShaderCompiler release..."
    $release = Invoke-RestMethod -Uri "https://api.github.com/repos/microsoft/DirectXShaderCompiler/releases/latest" -Headers @{ "User-Agent" = "backlot-shader-compiler" }
    $asset = $release.assets | Where-Object { $_.name -like "*dxc_*.zip" } | Select-Object -First 1
    if ($null -eq $asset) {
        throw "Could not find Windows dxc zip asset in DirectXShaderCompiler release $($release.tag_name)"
    }
    New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null
    $zipPath = Join-Path $cacheDir $asset.name
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $zipPath -Headers @{ "User-Agent" = "backlot-shader-compiler" }
    Expand-Archive -Path $zipPath -DestinationPath $cacheDir -Force
    Remove-Item -LiteralPath $zipPath -ErrorAction SilentlyContinue
    if (-not (Test-Path -LiteralPath $exePath)) {
        throw "Extracted DXC archive missing expected binary: $exePath"
    }
    return $exePath
}

function Find-DxcCandidates {
    param([string]$ExplicitPath)

    $candidates = New-Object System.Collections.Generic.List[string]

    if (-not [string]::IsNullOrWhiteSpace($ExplicitPath)) {
        if (-not (Test-Path -LiteralPath $ExplicitPath)) {
            throw "Explicit -DxcPath not found: $ExplicitPath"
        }
        $candidates.Add((Resolve-Path -LiteralPath $ExplicitPath).Path)
        return $candidates
    }

    # 1. Local Backlot official DXC cache (supports both DXIL + SPIR-V)
    if (-not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        $cached = Join-Path $env:LOCALAPPDATA "backlot\tools\dxc\bin\x64\dxc.exe"
        if (Test-Path -LiteralPath $cached) {
            $candidates.Add($cached)
        }
    }

    # 2. Vulkan SDK (ships SPIR-V-enabled DXC)
    $vulkanRoots = @()
    if (-not [string]::IsNullOrWhiteSpace($env:VULKAN_SDK)) {
        $vulkanRoots += $env:VULKAN_SDK
    }
    if (Test-Path -LiteralPath "C:\VulkanSDK") {
        $vulkanRoots += (Get-ChildItem -LiteralPath "C:\VulkanSDK" -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending |
            ForEach-Object { $_.FullName })
    }
    foreach ($root in $vulkanRoots) {
        $cand = Join-Path $root "Bin\dxc.exe"
        if (Test-Path -LiteralPath $cand) {
            $candidates.Add($cand)
        }
    }

    # 3. PATH
    $cmd = Get-Command dxc.exe -ErrorAction SilentlyContinue
    if ($null -ne $cmd) {
        $candidates.Add($cmd.Source)
    }

    # 4. Windows Kits 10 (DXIL-capable; usually compiled without SPIR-V CodeGen)
    $winKitsRoot = "C:\Program Files (x86)\Windows Kits\10\bin"
    if (Test-Path -LiteralPath $winKitsRoot) {
        Get-ChildItem -LiteralPath $winKitsRoot -Directory -ErrorAction SilentlyContinue |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName "x64\dxc.exe" } |
            Where-Object { Test-Path -LiteralPath $_ } |
            ForEach-Object { $candidates.Add($_) }
    }

    return $candidates
}

function Resolve-DxcExecutables {
    param(
        [string]$ExplicitPath,
        [switch]$AllowDownload
    )

    $candidates = Find-DxcCandidates -ExplicitPath $ExplicitPath
    $dxilExe  = $null
    $spirvExe = $null

    foreach ($cand in $candidates) {
        if ($null -eq $dxilExe) {
            $dxilExe = $cand
        }
        if ($null -eq $spirvExe -and (Test-DxcSupportsSpirv -ExePath $cand)) {
            $spirvExe = $cand
            # Prefer the SPIR-V-capable official DXC for both outputs when available.
            if ([string]::IsNullOrWhiteSpace($ExplicitPath)) {
                $dxilExe = $cand
            }
            break
        }
    }

    if ($null -eq $spirvExe -and $AllowDownload) {
        $downloaded = Install-OfficialDxc
        if (Test-DxcSupportsSpirv -ExePath $downloaded) {
            $spirvExe = $downloaded
            if ($null -eq $dxilExe) {
                $dxilExe = $downloaded
            }
        }
    }

    if ($null -eq $dxilExe) {
        throw "Could not locate dxc.exe on PATH, in Vulkan SDK, or in Windows Kits 10. Pass -DxcPath or -DownloadDxc."
    }
    if ($null -eq $spirvExe) {
        throw "Found DXC at '$dxilExe' for DXIL, but it was built without SPIR-V CodeGen. Install Vulkan SDK, pass -DxcPath pointing to official DirectXShaderCompiler dxc.exe, or re-run with -DownloadDxc."
    }

    return @{
        DxilExe  = $dxilExe
        SpirvExe = $spirvExe
    }
}

function Assert-DxilHeader {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path)) {
        throw "DXIL output missing: $Path"
    }
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 32) {
        throw "DXIL output too small ($($bytes.Length) bytes): $Path"
    }
    if ($bytes[0] -ne 0x44 -or $bytes[1] -ne 0x58 -or $bytes[2] -ne 0x42 -or $bytes[3] -ne 0x43) {
        throw "DXIL output does not start with DXBC magic: $Path"
    }
    return $bytes.Length
}

function Assert-SpirvHeader {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path)) {
        throw "SPIR-V output missing: $Path"
    }
    $bytes = [System.IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 20 -or ($bytes.Length % 4) -ne 0) {
        throw "SPIR-V output invalid length ($($bytes.Length) bytes): $Path"
    }
    # SPIR-V little-endian magic 0x07230203 -> [0x03, 0x02, 0x23, 0x07]
    if ($bytes[0] -ne 0x03 -or $bytes[1] -ne 0x02 -or $bytes[2] -ne 0x23 -or $bytes[3] -ne 0x07) {
        throw "SPIR-V output does not start with magic 0x07230203: $Path"
    }
    return $bytes.Length
}

function Invoke-DxcCompile {
    param(
        [string]$DxilExe,
        [string]$SpirvExe,
        [string]$SourcePath,
        [string]$Profile,
        [string]$EntryPoint,
        [string]$OutBasePath,
        [switch]$AllowIgnoredVkAttributesOnDxil
    )

    $dxilOut = "$OutBasePath.dxil"
    $spvOut  = "$OutBasePath.spv"

    Write-Host "[DXC] Compiling $(Split-Path $SourcePath -Leaf) ($EntryPoint / $Profile) -> DXIL"
    $dxilArgs = @("-T", $Profile, "-E", $EntryPoint, "-O3", "-WX")
    if ($AllowIgnoredVkAttributesOnDxil) {
        $dxilArgs += "-Wno-ignored-attributes"
    }
    $dxilArgs += @("-Fo", $dxilOut, $SourcePath)
    & $DxilExe @dxilArgs
    if ($LASTEXITCODE -ne 0) {
        throw "DXC DXIL compilation failed for $SourcePath ($EntryPoint) with exit code $LASTEXITCODE"
    }
    $dxilBytes = Assert-DxilHeader -Path $dxilOut

    Write-Host "[DXC] Compiling $(Split-Path $SourcePath -Leaf) ($EntryPoint / $Profile) -> SPIR-V (vulkan1.3)"
    & $SpirvExe "-spirv" "-fspv-target-env=vulkan1.3" "-T" $Profile "-E" $EntryPoint "-O3" "-WX" "-DBACKLOT_SPIRV=1" "-Fo" $spvOut $SourcePath
    if ($LASTEXITCODE -ne 0) {
        throw "DXC SPIR-V compilation failed for $SourcePath ($EntryPoint) with exit code $LASTEXITCODE"
    }
    $spvBytes = Assert-SpirvHeader -Path $spvOut

    Write-Host ("[OK]  {0} -> DXIL ({1} bytes, DXBC) + SPIR-V ({2} bytes, 0x07230203)" -f (Split-Path $OutBasePath -Leaf), $dxilBytes, $spvBytes)
}

$dxc = Resolve-DxcExecutables -ExplicitPath $DxcPath -AllowDownload:$DownloadDxc
Write-Host "[DXC] DXIL compiler : $($dxc.DxilExe)"
Write-Host "[DXC] SPIR-V compiler: $($dxc.SpirvExe)"
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

if ($Target -eq "All" -or $Target -eq "Tier2Deform") {
    $tier2Src = Join-Path $ShaderDir "backlot_tier2_deform.hlsl"
    if (-not (Test-Path -LiteralPath $tier2Src)) {
        throw "Required shader source not found: $tier2Src"
    }
    Invoke-DxcCompile `
        -DxilExe $dxc.DxilExe `
        -SpirvExe $dxc.SpirvExe `
        -SourcePath $tier2Src `
        -Profile "cs_6_0" `
        -EntryPoint "CSMain" `
        -OutBasePath (Join-Path $OutDir "backlot_tier2_deform")

    $tier2MfSrc = Join-Path $ShaderDir "backlot_tier2_material_feedback.hlsl"
    if (-not (Test-Path -LiteralPath $tier2MfSrc)) {
        throw "Required shader source not found: $tier2MfSrc"
    }
    Invoke-DxcCompile `
        -DxilExe $dxc.DxilExe `
        -SpirvExe $dxc.SpirvExe `
        -SourcePath $tier2MfSrc `
        -Profile "cs_6_0" `
        -EntryPoint "CSMainMaterialFeedback" `
        -OutBasePath (Join-Path $OutDir "backlot_tier2_material_feedback")
}

if ($Target -eq "All" -or $Target -eq "Overlay") {
    $overlaySrc = Join-Path $ShaderDir "backlot_overlay.hlsl"
    if (Test-Path -LiteralPath $overlaySrc) {
        $overlayText = Get-Content -LiteralPath $overlaySrc -Raw
        if ($overlayText -match "\bVSMain\b") {
            Invoke-DxcCompile `
                -DxilExe $dxc.DxilExe `
                -SpirvExe $dxc.SpirvExe `
                -SourcePath $overlaySrc `
                -Profile "vs_6_0" `
                -EntryPoint "VSMain" `
                -OutBasePath (Join-Path $OutDir "backlot_overlay_vs") `
                -AllowIgnoredVkAttributesOnDxil
        }
        if ($overlayText -match "\bPSMain\b") {
            Invoke-DxcCompile `
                -DxilExe $dxc.DxilExe `
                -SpirvExe $dxc.SpirvExe `
                -SourcePath $overlaySrc `
                -Profile "ps_6_0" `
                -EntryPoint "PSMain" `
                -OutBasePath (Join-Path $OutDir "backlot_overlay_ps") `
                -AllowIgnoredVkAttributesOnDxil
        }
    }
}

Write-Host "[DONE] All requested Backlot shaders compiled cleanly with 0 errors and 0 warnings."
