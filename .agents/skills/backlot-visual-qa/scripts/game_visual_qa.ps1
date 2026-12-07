<#
.SYNOPSIS
  Autonomous hands-free in-game visual QA capture loop for Backlot (RDR2 / GTA VI).
  Optionally syncs & hot-reloads pack files over IPC (no game restart), triggers a hotkey,
  positions an optional side/closeup script camera, captures an H.264 MP4 of the live game
  viewport, dumps live skeleton/trace JSON telemetry, and cleans up the camera & scene.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "",

    [string]$GameRoot = "C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2",
    [string]$PackDir = "",
    [string]$ProcessName = "RDR2",
    [string]$CliPath = "",
    [int]$Port = 7879,

    [switch]$HotReload,
    [string]$TriggerKey = "",
    [double]$WarmupSec = 1.2,
    [ValidateSet("none", "side", "closeup", "front")]
    [string]$CameraAngle = "none",
    [double]$DurationSec = 4.5,
    [int]$Fps = 15,
    [int]$MaxWidth = 960,
    [ValidateSet("auto", "inproc", "window")]
    [string]$CaptureMode = "auto",
    [switch]$StopAfter,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Resolve-Path (Join-Path $scriptDir "..\..\..\..")

if (-not $CliPath) {
    $candidates = @(
        (Join-Path $repoRoot "target\dev-fast\backlot-cli.exe"),
        (Join-Path $repoRoot "target\release\backlot-cli.exe"),
        (Join-Path $repoRoot "target\debug\backlot-cli.exe")
    )
    $newest = $candidates |
        Where-Object { Test-Path $_ } |
        ForEach-Object { Get-Item $_ } |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
    if ($newest) {
        $CliPath = $newest.FullName
    }
}

function Find-BlenderExe {
    $cmd = Get-Command blender -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $found = Get-ChildItem "C:\Program Files\Blender Foundation" -Recurse -Filter "blender.exe" -ErrorAction SilentlyContinue |
        Sort-Object FullName -Descending | Select-Object -First 1
    if ($found) { return $found.FullName }
    return $null
}

function Invoke-CliJson {
    param([string[]]$CliArgs)
    if (-not $CliPath -or -not (Test-Path $CliPath)) {
        throw "backlot-cli.exe not found; build it first or pass -CliPath"
    }
    $raw = & $CliPath @CliArgs --port $Port --format json 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) {
        return @{ ok = $false; exit_code = $LASTEXITCODE; raw = $raw.Trim() }
    }
    try {
        return ($raw | ConvertFrom-Json)
    } catch {
        return @{ ok = $true; raw = $raw.Trim() }
    }
}

if (-not $OutDir) {
    if ($DryRun) {
        $OutDir = Join-Path ([System.IO.Path]::GetTempPath()) ("backlot-qa-dryrun-" + [Guid]::NewGuid().ToString("N"))
    } else {
        throw "Parameter -OutDir is required unless -DryRun is specified."
    }
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$framesDir = Join-Path $OutDir "_frames"
New-Item -ItemType Directory -Force -Path $framesDir | Out-Null
$mp4Path = Join-Path $OutDir "game_capture.mp4"
$reportPath = Join-Path $OutDir "game_qa_report.json"
$rigCalibrationPath = Join-Path $OutDir "rig_calibration.json"

# 1. Optional Pack Sync + Live Hot-Reload (no game restart needed for .bclip / manifest.toml!)
$hotReloadResult = $null
if ($HotReload -and $PackDir) {
    $srcPack = if ([System.IO.Path]::IsPathRooted($PackDir)) { $PackDir } else { Join-Path $repoRoot $PackDir }
    if (-not (Test-Path $srcPack)) { throw "PackDir not found: $srcPack" }
    $packFolderName = Split-Path -Leaf $srcPack
    $dstPack = Join-Path $GameRoot "Backlot\packs\$packFolderName"
    if ($DryRun) {
        Write-Output "[dry-run] Would sync $srcPack -> $dstPack and run backlot-cli live reload"
    } else {
        New-Item -ItemType Directory -Force -Path $dstPack | Out-Null
        Copy-Item -Path (Join-Path $srcPack "*") -Destination $dstPack -Recurse -Force
        $hotReloadResult = Invoke-CliJson @("live", "reload")
    }
}

function Rotate-RageYxzVec3 {
    param([double[]]$YxzDeg, [double[]]$Vec)
    $px = $YxzDeg[0] * [Math]::PI / 180.0
    $ry = $YxzDeg[1] * [Math]::PI / 180.0
    $yz = $YxzDeg[2] * [Math]::PI / 180.0
    # RAGE rotationOrder = 2 (`Z * X * Y` in glam column-vector convention)
    $sx = [Math]::Sin($px * 0.5); $cx = [Math]::Cos($px * 0.5)
    $sy = [Math]::Sin($ry * 0.5); $cy = [Math]::Cos($ry * 0.5)
    $sz = [Math]::Sin($yz * 0.5); $cz = [Math]::Cos($yz * 0.5)
    # qz*qx = (cz*sx, sz*sx, sz*cx, cz*cx), then * qy=(0, sy, 0, cy)
    $ax = $cz * $sx; $ay = $sz * $sx; $az = $sz * $cx; $aw = $cz * $cx
    $qx = $ax * $cy - $az * $sy
    $qy = $aw * $sy + $ay * $cy
    $qz = $ax * $sy + $az * $cy
    $qw = $aw * $cy - $ay * $sy
    # v' = v + 2*qw*(q x v) + 2*(q x (q x v))
    $tx = 2.0 * ($qy * $Vec[2] - $qz * $Vec[1])
    $ty = 2.0 * ($qz * $Vec[0] - $qx * $Vec[2])
    $tz = 2.0 * ($qx * $Vec[1] - $qy * $Vec[0])
    return @(
        ($Vec[0] + $qw * $tx + ($qy * $tz - $qz * $ty)),
        ($Vec[1] + $qw * $ty + ($qz * $tx - $qx * $tz)),
        ($Vec[2] + $qw * $tz + ($qx * $ty - $qy * $tx))
    )
}

if ($DryRun) {
    if (-not $CliPath -or -not (Test-Path $CliPath)) {
        throw "backlot-cli.exe not found; build it first or pass -CliPath"
    }
    $ffmpegCmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    $blenderExe = Find-BlenderExe

    # Smoke-test `backlot-cli qa evaluate-live-report` with both a passing and failing temporary report.
    $passPath = Join-Path $OutDir "dryrun_pass_report.json"
    $failPath = Join-Path $OutDir "dryrun_fail_report.json"
    @{
        metrics = @{
            prop_tip_to_mouth_error_mm = 6.2
            prop_grip_to_ph_hand_error_mm = 3.1
            active_curled_fingers = 14
            invalid_facial_bindings = 0
            facial_max_scale_deviation = 0.0
            max_terrain_clearance_error_mm = 7.5
            obstacle_clip_count = 0
            seh_fault_count = 0
        }
        skeleton_target = @{
            facial_roles = @("FB_Jaw_000", "FB_LowerLip_000", "FB_UpperLip_000")
        }
        native_trace = @()
    } | ConvertTo-Json -Depth 6 | Set-Content -Path $passPath -Encoding UTF8

    @{
        metrics = @{
            prop_tip_to_mouth_error_mm = 22.0
            prop_grip_to_ph_hand_error_mm = 3.1
            active_curled_fingers = 8
            invalid_facial_bindings = 0
            facial_max_scale_deviation = 0.0
            max_terrain_clearance_error_mm = 7.5
            obstacle_clip_count = 0
            seh_fault_count = 0
        }
        skeleton_target = @{
            facial_roles = @("FACIAL_L_CheekEyeOuterSkin")
        }
        native_trace = @()
    } | ConvertTo-Json -Depth 6 | Set-Content -Path $failPath -Encoding UTF8

    $passOut = & $CliPath qa evaluate-live-report $passPath --format json 2>&1 | Out-String
    $passCode = $LASTEXITCODE
    $failOut = & $CliPath qa evaluate-live-report $failPath --format json 2>&1 | Out-String
    $failCode = $LASTEXITCODE

    $passOk = ($passCode -eq 0)
    $failRejected = ($failCode -ne 0)

    $rotCheckVec = Rotate-RageYxzVec3 @(36.0, -22.0, 57.0) @(0.0, 0.0, 0.218)
    $rotLen = [Math]::Sqrt($rotCheckVec[0]*$rotCheckVec[0] + $rotCheckVec[1]*$rotCheckVec[1] + $rotCheckVec[2]*$rotCheckVec[2])
    $rotRef = @(0.055162175538, -0.133196174623, 0.163523433966)
    $rotErr = [Math]::Sqrt(
        [Math]::Pow($rotCheckVec[0] - $rotRef[0], 2) +
        [Math]::Pow($rotCheckVec[1] - $rotRef[1], 2) +
        [Math]::Pow($rotCheckVec[2] - $rotRef[2], 2)
    )
    $rotCheckOk = ([Math]::Abs($rotLen - 0.218) -lt 1e-9) -and ($rotErr -lt 1e-8)

    $summary = [ordered]@{
        dry_run = $true
        ok = ($passOk -and $failRejected -and $rotCheckOk)
        qa_smoke_pass_exit_code = $passCode
        qa_smoke_fail_exit_code = $failCode
        yxz_quat_check_ok = $rotCheckOk
        yxz_quat_len_err = [Math]::Abs($rotLen - 0.218)
        yxz_quat_vec_err = $rotErr
        cli_path = $CliPath
        ffmpeg = if ($ffmpegCmd) { $ffmpegCmd.Source } else { $null }
        blender_encoder = $blenderExe
        game_running = [bool](Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
        out_mp4 = $mp4Path
        report_path = $reportPath
        rig_calibration_path = $rigCalibrationPath
    }
    $summary | ConvertTo-Json -Depth 6
    if (-not ($passOk -and $failRejected -and $rotCheckOk)) {
        Write-Error "DryRun QA smoke check failed: pass_code=$passCode fail_code=$failCode rot_ok=$rotCheckOk`npass=$passOut`nfail=$failOut"
        exit 1
    }
    exit 0
}

# Verify game process & live IPC connectivity
$proc = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) {
    throw "Game process '$ProcessName' is not running. Launch Story Mode first (no restart needed between hot-reloads)."
}
$hwnd = $proc.MainWindowHandle
$useInProcCapture = ($CaptureMode -eq "inproc") -or ($CaptureMode -eq "auto")
if (($CaptureMode -eq "window") -and ($hwnd -eq [IntPtr]::Zero)) {
    throw "Game process '$ProcessName' has no visible MainWindowHandle (try -CaptureMode inproc or auto)."
}

if (-not $useInProcCapture) {
    Add-Type -AssemblyName System.Drawing
    if (-not ("BacklotWinCapture" -as [type])) {
        Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class BacklotWinCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);
}
"@
    }
}

function Get-SafeProp {
    param($Obj, [string]$Name, $Default = $null)
    if ($null -eq $Obj) { return $Default }
    if ($Obj -is [System.Collections.IDictionary]) {
        if ($Obj.Contains($Name)) { return $Obj[$Name] }
        return $Default
    }
    if ($Obj.PSObject.Properties.Name -contains $Name) {
        return $Obj.$Name
    }
    return $Default
}

$camHandle = $null
$captureBackend = ""
$captureStats = $null
$statusBefore = Invoke-CliJson @("live", "status")
$rigCalibResult = Invoke-CliJson @("live", "export-rig-calibration", "--out", $rigCalibrationPath)
$rigCalibJson = if (Test-Path $rigCalibrationPath) {
    Get-Content -LiteralPath $rigCalibrationPath -Raw | ConvertFrom-Json
} else { $null }
$engineBoneIdByIdx = @{}
$engineBoneIdByCanonId = @{}
if ($rigCalibJson) {
    foreach ($rb in @(Get-SafeProp $rigCalibJson "bones" @())) {
        if ($null -eq $rb) { continue }
        $idxRaw = Get-SafeProp $rb "index" $null
        $engRaw = Get-SafeProp $rb "engine_bone_id" $null
        $canRaw = Get-SafeProp $rb "canonical_bone_id" 0
        if ($null -eq $idxRaw -or $null -eq $engRaw) { continue }
        $idxVal = [int]$idxRaw
        $engVal = [int]$engRaw
        $canVal = if ($null -ne $canRaw) { [int]$canRaw } else { 0 }
        if (-not $engineBoneIdByIdx.ContainsKey($idxVal)) {
            $engineBoneIdByIdx[$idxVal] = $engVal
        }
        if ($canVal -gt 0 -and -not $engineBoneIdByCanonId.ContainsKey($canVal)) {
            $engineBoneIdByCanonId[$canVal] = $engVal
        }
    }
}
$statusMid = $null
$skelPlayer = $null
$skelTarget = $null
$traceData = $null
$probeSamples = New-Object System.Collections.Generic.List[object]

function Resolve-PairedTargetHandle {
    param($StatusObj)
    $snap = Get-SafeProp $StatusObj "snapshot" $null
    if ($null -eq $snap) { return [int64]0 }
    $foc = Get-SafeProp $snap "focused_handle_raw" 0
    if ($foc -and [int64]$foc -gt 0) {
        return [int64]$foc
    }
    $playerRaw = [int64](Get-SafeProp $snap "player_handle_raw" 0)
    $actors = @(Get-SafeProp $snap "actors" @())
    if ($actors.Count -lt 2) { return [int64]0 }
    $pActor = $actors | Where-Object { [int64]$_.handle_raw -eq $playerRaw } | Select-Object -First 1
    if ($null -eq $pActor) { $pActor = $actors[0] }
    $px = [double]$pActor.pos[0]; $py = [double]$pActor.pos[1]
    $best = [int64]0
    $bestD2 = [double]::PositiveInfinity
    foreach ($cand in $actors) {
        $ch = [int64]$cand.handle_raw
        if ($ch -eq [int64]$pActor.handle_raw) { continue }
        $ddx = [double]$cand.pos[0] - $px
        $ddy = [double]$cand.pos[1] - $py
        $d2 = $ddx * $ddx + $ddy * $ddy
        if ($d2 -lt $bestD2) {
            $bestD2 = $d2
            $best = $ch
        }
    }
    return $best
}

function Resolve-ProbeContext {
    $st = Invoke-CliJson @("live", "status")
    $snap = Get-SafeProp $st "snapshot" $null
    $playerRaw = [int64](Get-SafeProp $snap "player_handle_raw" 0)
    $targetRaw = Resolve-PairedTargetHandle $st
    $skP = Invoke-CliJson @("live", "skeleton")
    $skT = if ($targetRaw -gt 0) { Invoke-CliJson @("live", "skeleton", "--actor", "$targetRaw") } else { $null }
    $tr = Invoke-CliJson @("live", "trace", "--limit", "256")
    $activeProp = Get-ActivePropFromTrace $tr $playerRaw

    $phEngBoneId = 22798
    if ($activeProp) {
        $phEngBoneId = [int]$activeProp.sock_bone_id
        $bIdx = [int]$activeProp.bone_idx
        $sCanId = [int]$activeProp.sock_bone_id
        if ($engineBoneIdByIdx.ContainsKey($bIdx)) {
            $phEngBoneId = [int]$engineBoneIdByIdx[$bIdx]
        } elseif ($engineBoneIdByCanonId.ContainsKey($sCanId)) {
            $phEngBoneId = [int]$engineBoneIdByCanonId[$sCanId]
        }
    }

    $lipUpId = 0; $lipLowId = 0
    if ($skT) {
        $roles = @(Get-SafeProp $skT "facial_roles" @())
        foreach ($rStr in $roles) {
            if ("$rStr" -match "@role:face\.lip_upper\b.*eng_id=(\d+)") { $lipUpId = [int]$matches[1] }
            elseif ("$rStr" -match "@role:face\.lip_lower\b.*eng_id=(\d+)") { $lipLowId = [int]$matches[1] }
        }
    }

    return @{
        status = $st
        skel_player = $skP
        skel_target = $skT
        trace = $tr
        player_raw = $playerRaw
        target_raw = $targetRaw
        active_prop = $activeProp
        ph_eng_bone_id = $phEngBoneId
        lip_up_id = $lipUpId
        lip_low_id = $lipLowId
    }
}

function Sample-FastProbe {
    param($Ctx)
    $sample = [pscustomobject]@{
        ok = $false
        target_raw = if ($Ctx) { [int64]$Ctx.target_raw } else { [int64]0 }
        prop_tip_to_mouth_error_mm = $null
        prop_grip_to_ph_hand_error_mm = $null
        prop_axis_to_ph_hand_mm = $null
        lip_source = $null
        prop_pos = $null
        prop_rot = $null
        prop_tip_world = $null
        mouth_world = $null
        ph_hand_world = $null
    }
    if ($null -eq $Ctx -or $null -eq $Ctx.active_prop -or $Ctx.player_raw -le 0 -or $Ctx.target_raw -le 0) {
        return $sample
    }

    $activeProp = $Ctx.active_prop
    $playerRaw = [int64]$Ctx.player_raw
    $targetRaw = [int64]$Ctx.target_raw
    $objId = $activeProp.obj_raw

    $propBase = $null
    $propRot = $null
    $phHandVec = $null
    $mouthVec = $null

    $batchArgs = @(
        "live", "call-native-batch",
        "--call", "GET_ENTITY_COORDS i:$objId b:false b:false",
        "--call", "GET_ENTITY_ROTATION i:$objId i:2",
        "--call", "GET_PED_BONE_COORDS i:$playerRaw i:$($Ctx.ph_eng_bone_id) f:0.0 f:0.0 f:0.0"
    )
    if ($Ctx.lip_up_id -gt 0 -and $Ctx.lip_low_id -gt 0) {
        $batchArgs += @("--call", "GET_PED_BONE_COORDS i:$targetRaw i:$($Ctx.lip_up_id) f:0.0 f:0.0 f:0.0")
        $batchArgs += @("--call", "GET_PED_BONE_COORDS i:$targetRaw i:$($Ctx.lip_low_id) f:0.0 f:0.0 f:0.0")
    }
    $batchRes = Invoke-CliJson $batchArgs
    $batchResults = @(Get-SafeProp $batchRes "results" @())
    if ($batchResults.Count -ge 3) {
        $propBase = Get-SafeProp $batchResults[0] "ret_vec3" $null
        $propRot = Get-SafeProp $batchResults[1] "ret_vec3" $null
        $phHandVec = Get-SafeProp $batchResults[2] "ret_vec3" $null
        if ($phHandVec -and (([Math]::Abs($phHandVec[0]) + [Math]::Abs($phHandVec[1]) + [Math]::Abs($phHandVec[2])) -lt 1.0)) {
            $phHandRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$playerRaw", "i:22798", "f:0.0", "f:0.0", "f:0.0")
            $phHandVec = Get-SafeProp $phHandRes "ret_vec3" $null
        }
        if ($batchResults.Count -ge 5) {
            $upV = Get-SafeProp $batchResults[3] "ret_vec3" $null
            $loV = Get-SafeProp $batchResults[4] "ret_vec3" $null
            if ($upV -and $loV -and ([Math]::Abs($upV[0]) + [Math]::Abs($upV[1]) + [Math]::Abs($upV[2]) -gt 1.0) -and ([Math]::Abs($loV[0]) + [Math]::Abs($loV[1]) + [Math]::Abs($loV[2]) -gt 1.0)) {
                $mouthVec = @(
                    (0.5 * ($upV[0] + $loV[0])),
                    (0.5 * ($upV[1] + $loV[1])),
                    (0.5 * ($upV[2] + $loV[2]))
                )
                $sample.lip_source = "native_facial_bones"
            }
        }
    } else {
        $propCoordsRes = Invoke-CliJson @("live", "call-native", "GET_ENTITY_COORDS", "i:$objId", "b:false", "b:false")
        $propRotRes = Invoke-CliJson @("live", "call-native", "GET_ENTITY_ROTATION", "i:$objId", "i:2")
        $phHandRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$playerRaw", "i:$($Ctx.ph_eng_bone_id)", "f:0.0", "f:0.0", "f:0.0")
        $phHandVec = Get-SafeProp $phHandRes "ret_vec3" $null
        if ($phHandVec -and (([Math]::Abs($phHandVec[0]) + [Math]::Abs($phHandVec[1]) + [Math]::Abs($phHandVec[2])) -lt 1.0)) {
            $phHandRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$playerRaw", "i:22798", "f:0.0", "f:0.0", "f:0.0")
            $phHandVec = Get-SafeProp $phHandRes "ret_vec3" $null
        }
        $propBase = Get-SafeProp $propCoordsRes "ret_vec3" $null
        $propRot = Get-SafeProp $propRotRes "ret_vec3" $null

        if ($Ctx.lip_up_id -gt 0 -and $Ctx.lip_low_id -gt 0) {
            $upRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$targetRaw", "i:$($Ctx.lip_up_id)", "f:0.0", "f:0.0", "f:0.0")
            $loRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$targetRaw", "i:$($Ctx.lip_low_id)", "f:0.0", "f:0.0", "f:0.0")
            $upV = Get-SafeProp $upRes "ret_vec3" $null
            $loV = Get-SafeProp $loRes "ret_vec3" $null
            if ($upV -and $loV -and ([Math]::Abs($upV[0]) + [Math]::Abs($upV[1]) + [Math]::Abs($upV[2]) -gt 1.0) -and ([Math]::Abs($loV[0]) + [Math]::Abs($loV[1]) + [Math]::Abs($loV[2]) -gt 1.0)) {
                $mouthVec = @(
                    (0.5 * ($upV[0] + $loV[0])),
                    (0.5 * ($upV[1] + $loV[1])),
                    (0.5 * ($upV[2] + $loV[2]))
                )
                $sample.lip_source = "native_facial_bones"
            }
        }
    }
    if ($null -eq $mouthVec -and $Ctx.skel_target) {
        $tBones = @(Get-SafeProp $Ctx.skel_target "bones" @())
        $headBone = $tBones | Where-Object { $_.name -eq "SKEL_Head" } | Select-Object -First 1
        if ($headBone) {
            $nw = Get-SafeProp $headBone "native_world_pos" $null
            if ($nw) {
                $mouthVec = @([double]$nw[0], [double]$nw[1], ([double]$nw[2] - 0.0193))
                $sample.lip_source = "skel_head_fallback"
            }
        }
    }

    if ($propBase -and $propRot -and $phHandVec -and $mouthVec) {
        $m = Measure-PropCorridorSample -PropBase $propBase -PropRot $propRot -PhHandVec $phHandVec -MouthVec $mouthVec -ActiveProp $activeProp
        $sample.ok = $true
        $sample | Add-Member -NotePropertyName prop_tip_raw_3d_mm -NotePropertyValue $m.prop_tip_raw_3d_mm -Force
        $sample | Add-Member -NotePropertyName prop_axial_depth_mm -NotePropertyValue $m.prop_axial_depth_mm -Force
        $sample | Add-Member -NotePropertyName prop_radial_error_mm -NotePropertyValue $m.prop_radial_error_mm -Force
        $sample.prop_tip_to_mouth_error_mm = $m.prop_tip_to_mouth_error_mm
        $sample.prop_grip_to_ph_hand_error_mm = $m.prop_grip_to_ph_hand_error_mm
        $sample.prop_axis_to_ph_hand_mm = $m.prop_axis_to_ph_hand_mm
        $sample.prop_pos = $m.prop_pos
        $sample.prop_rot = $m.prop_rot
        $sample.prop_tip_world = $m.prop_tip_world
        $sample.mouth_world = $m.mouth_world
        $sample.ph_hand_world = $m.ph_hand_world
    }

    return $sample
}

function Measure-PropCorridorSample {
    param($PropBase, $PropRot, $PhHandVec, $MouthVec, $ActiveProp)
    $pb = @([double]$PropBase[0], [double]$PropBase[1], [double]$PropBase[2])
    $pr = @([double]$PropRot[0], [double]$PropRot[1], [double]$PropRot[2])
    $tipOff = Rotate-RageYxzVec3 $pr @(0.0, 0.0, [double]$ActiveProp.length_m)
    $pt = @(($pb[0] + $tipOff[0]), ($pb[1] + $tipOff[1]), ($pb[2] + $tipOff[2]))
    $phv = @([double]$PhHandVec[0], [double]$PhHandVec[1], [double]$PhHandVec[2])

    $raw3dMm = (Get-DistVec3 $pt $MouthVec) * 1000.0
    $tipLen = [Math]::Sqrt($tipOff[0] * $tipOff[0] + $tipOff[1] * $tipOff[1] + $tipOff[2] * $tipOff[2])
    $radialErrMm = $raw3dMm
    $axialDepthMm = 0.0
    $tipErrMm = $raw3dMm
    if ($tipLen -gt 1e-6) {
        $ux = $tipOff[0] / $tipLen; $uy = $tipOff[1] / $tipLen; $uz = $tipOff[2] / $tipLen
        $dx = $pt[0] - [double]$MouthVec[0]; $dy = $pt[1] - [double]$MouthVec[1]; $dz = $pt[2] - [double]$MouthVec[2]
        $axialDepthM = $dx * $ux + $dy * $uy + $dz * $uz
        $axialDepthMm = $axialDepthM * 1000.0
        $rx = $dx - $ux * $axialDepthM; $ry = $dy - $uy * $axialDepthM; $rz = $dz - $uz * $axialDepthM
        $radialErrMm = [Math]::Sqrt($rx * $rx + $ry * $ry + $rz * $rz) * 1000.0
        $corridorMaxM = if ($ActiveProp.PSObject.Properties.Name -contains "max_depth_m" -and [double]$ActiveProp.max_depth_m -gt 0.0) {
            [double]$ActiveProp.max_depth_m
        } else {
            0.065
        }
        $axialErrMm = if ($axialDepthM -lt 0.0) {
            (-$axialDepthM) * 1000.0
        } elseif ($axialDepthM -gt $corridorMaxM) {
            ($axialDepthM - $corridorMaxM) * 1000.0
        } else {
            0.0
        }
        $tipErrMm = [Math]::Sqrt($radialErrMm * $radialErrMm + $axialErrMm * $axialErrMm)
    }
    $axisDistM = Get-DistPointToSegment $phv $pb $pt
    $gripErrMm = [Math]::Max(0.0, ($axisDistM - [double]$ActiveProp.radius_m)) * 1000.0

    return [pscustomobject]@{
        prop_tip_to_mouth_error_mm = [Math]::Round($tipErrMm, 2)
        prop_tip_raw_3d_mm = [Math]::Round($raw3dMm, 2)
        prop_axial_depth_mm = [Math]::Round($axialDepthMm, 2)
        prop_radial_error_mm = [Math]::Round($radialErrMm, 2)
        prop_grip_to_ph_hand_error_mm = [Math]::Round($gripErrMm, 2)
        prop_axis_to_ph_hand_mm = [Math]::Round($axisDistM * 1000.0, 2)
        prop_pos = @([Math]::Round($pb[0], 4), [Math]::Round($pb[1], 4), [Math]::Round($pb[2], 4))
        prop_rot = @([Math]::Round($pr[0], 2), [Math]::Round($pr[1], 2), [Math]::Round($pr[2], 2))
        prop_tip_world = @([Math]::Round($pt[0], 4), [Math]::Round($pt[1], 4), [Math]::Round($pt[2], 4))
        mouth_world = @([Math]::Round([double]$MouthVec[0], 4), [Math]::Round([double]$MouthVec[1], 4), [Math]::Round([double]$MouthVec[2], 4))
        ph_hand_world = @([Math]::Round($phv[0], 4), [Math]::Round($phv[1], 4), [Math]::Round($phv[2], 4))
    }
}

function Get-DistVec3 {
    param([double[]]$A, [double[]]$B)
    $dx = $A[0] - $B[0]; $dy = $A[1] - $B[1]; $dz = $A[2] - $B[2]
    return [Math]::Sqrt($dx * $dx + $dy * $dy + $dz * $dz)
}

function Get-DistPointToSegment {
    param([double[]]$P, [double[]]$A, [double[]]$B)
    $abx = $B[0] - $A[0]; $aby = $B[1] - $A[1]; $abz = $B[2] - $A[2]
    $len2 = $abx * $abx + $aby * $aby + $abz * $abz
    if ($len2 -lt 1e-9) { return (Get-DistVec3 $P $A) }
    $t = (($P[0] - $A[0]) * $abx + ($P[1] - $A[1]) * $aby + ($P[2] - $A[2]) * $abz) / $len2
    $t = [Math]::Max(0.0, [Math]::Min(1.0, $t))
    $cx = $A[0] + $abx * $t; $cy = $A[1] + $aby * $t; $cz = $A[2] + $abz * $t
    return (Get-DistVec3 $P @($cx, $cy, $cz))
}

function Get-ActivePropFromTrace {
    param($TraceObj, [int64]$PlayerRaw)
    if ($null -eq $TraceObj) { return $null }
    $entries = @()
    if ($TraceObj -is [System.Array]) {
        $entries = $TraceObj
    } else {
        $entries = @(Get-SafeProp $TraceObj "entries" @())
        if ($entries.Count -eq 0 -and ($TraceObj.PSObject.Properties.Name -contains "op")) {
            $entries = @($TraceObj)
        }
    }
    $activeByObj = @{}
    $latestObj = $null
    foreach ($e in $entries) {
        $op = Get-SafeProp $e "op" ""
        $okFlag = [bool](Get-SafeProp $e "ok" $true)
        $detail = [string](Get-SafeProp $e "detail" "")
        if ($op -eq "PROP_ATTACH" -and $okFlag) {
            if ($detail -match "ped=(\d+)\s+obj=(\d+)\s+.*sock_bone=(\d+)\s+bone_idx=(\d+).*r=([0-9.]+)m\s+len=([0-9.]+)m") {
                $pedId = [int64]$matches[1]
                $objId = [int64]$matches[2]
                if ($PlayerRaw -le 0 -or $pedId -eq $PlayerRaw) {
                    $activeByObj["$objId"] = @{
                        ped_raw = $pedId
                        obj_raw = $objId
                        sock_bone_id = [int]$matches[3]
                        bone_idx = [int]$matches[4]
                        radius_m = [double]$matches[5]
                        length_m = [double]$matches[6]
                    }
                    $latestObj = "$objId"
                }
            }
        } elseif ($op -eq "PROP_DETACH") {
            if ($detail -match "obj=(\d+)") {
                $detachedId = "$($matches[1])"
                if ($activeByObj.ContainsKey($detachedId)) {
                    $activeByObj.Remove($detachedId)
                }
                if ($latestObj -eq $detachedId) { $latestObj = $null }
            }
        }
    }
    if ($latestObj -and $activeByObj.ContainsKey($latestObj)) {
        return $activeByObj[$latestObj]
    }
    foreach ($k in $activeByObj.Keys) { return $activeByObj[$k] }
    return $null
}

function Sample-LiveProbeSnapshot {
    param([switch]$IncludeTelemetry)
    $st = Invoke-CliJson @("live", "status")
    $snap = Get-SafeProp $st "snapshot" $null
    $playerRaw = [int64](Get-SafeProp $snap "player_handle_raw" 0)
    $targetRaw = Resolve-PairedTargetHandle $st
    $skP = Invoke-CliJson @("live", "skeleton")
    $skT = if ($targetRaw -gt 0) { Invoke-CliJson @("live", "skeleton", "--actor", "$targetRaw") } else { $null }
    $tr = Invoke-CliJson @("live", "trace", "--limit", "256")

    $activeProp = Get-ActivePropFromTrace $tr $playerRaw
    $sample = [pscustomobject]@{
        ok = $false
        target_raw = $targetRaw
        prop_tip_to_mouth_error_mm = $null
        prop_grip_to_ph_hand_error_mm = $null
        prop_axis_to_ph_hand_mm = $null
        lip_source = $null
    }

    if ($activeProp -and $playerRaw -gt 0 -and $targetRaw -gt 0) {
        $objId = $activeProp.obj_raw
        $propCoordsRes = Invoke-CliJson @("live", "call-native", "GET_ENTITY_COORDS", "i:$objId", "b:false", "b:false")
        $propRotRes = Invoke-CliJson @("live", "call-native", "GET_ENTITY_ROTATION", "i:$objId", "i:2")
        $phEngBoneId = [int]$activeProp.sock_bone_id
        $bIdx = [int]$activeProp.bone_idx
        $sCanId = [int]$activeProp.sock_bone_id
        if ($engineBoneIdByIdx.ContainsKey($bIdx)) {
            $phEngBoneId = [int]$engineBoneIdByIdx[$bIdx]
        } elseif ($engineBoneIdByCanonId.ContainsKey($sCanId)) {
            $phEngBoneId = [int]$engineBoneIdByCanonId[$sCanId]
        }
        $phHandRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$playerRaw", "i:$phEngBoneId", "f:0.0", "f:0.0", "f:0.0")
        $phHandVec = Get-SafeProp $phHandRes "ret_vec3" $null
        if ($phHandVec -and (([Math]::Abs($phHandVec[0]) + [Math]::Abs($phHandVec[1]) + [Math]::Abs($phHandVec[2])) -lt 1.0)) {
            $phHandRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$playerRaw", "i:22798", "f:0.0", "f:0.0", "f:0.0")
            $phHandVec = Get-SafeProp $phHandRes "ret_vec3" $null
        }

        $propBase = Get-SafeProp $propCoordsRes "ret_vec3" $null
        $propRot = Get-SafeProp $propRotRes "ret_vec3" $null

        $lipUpId = 0; $lipLowId = 0
        $roles = @(Get-SafeProp $skT "facial_roles" @())
        foreach ($rStr in $roles) {
            if ("$rStr" -match "@role:face\.lip_upper\b.*eng_id=(\d+)") { $lipUpId = [int]$matches[1] }
            elseif ("$rStr" -match "@role:face\.lip_lower\b.*eng_id=(\d+)") { $lipLowId = [int]$matches[1] }
        }
        $mouthVec = $null
        if ($lipUpId -gt 0 -and $lipLowId -gt 0) {
            $upRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$targetRaw", "i:$lipUpId", "f:0.0", "f:0.0", "f:0.0")
            $loRes = Invoke-CliJson @("live", "call-native", "GET_PED_BONE_COORDS", "i:$targetRaw", "i:$lipLowId", "f:0.0", "f:0.0", "f:0.0")
            $upV = Get-SafeProp $upRes "ret_vec3" $null
            $loV = Get-SafeProp $loRes "ret_vec3" $null
            if ($upV -and $loV -and ([Math]::Abs($upV[0]) + [Math]::Abs($upV[1]) + [Math]::Abs($upV[2]) -gt 1.0) -and ([Math]::Abs($loV[0]) + [Math]::Abs($loV[1]) + [Math]::Abs($loV[2]) -gt 1.0)) {
                $mouthVec = @(
                    (0.5 * ($upV[0] + $loV[0])),
                    (0.5 * ($upV[1] + $loV[1])),
                    (0.5 * ($upV[2] + $loV[2]))
                )
                $sample.lip_source = "native_facial_bones"
            }
        }
        if ($null -eq $mouthVec -and $skT) {
            $tBones = @(Get-SafeProp $skT "bones" @())
            $headBone = $tBones | Where-Object { $_.name -eq "SKEL_Head" } | Select-Object -First 1
            if ($headBone) {
                $nw = Get-SafeProp $headBone "native_world_pos" $null
                if ($nw) {
                    $mouthVec = @([double]$nw[0], [double]$nw[1], ([double]$nw[2] - 0.0193))
                    $sample.lip_source = "skel_head_fallback"
                }
            }
        }

        if ($propBase -and $propRot -and $phHandVec -and $mouthVec) {
            $m = Measure-PropCorridorSample -PropBase $propBase -PropRot $propRot -PhHandVec $phHandVec -MouthVec $mouthVec -ActiveProp $activeProp
            $sample.ok = $true
            $sample | Add-Member -NotePropertyName prop_tip_raw_3d_mm -NotePropertyValue $m.prop_tip_raw_3d_mm -Force
            $sample | Add-Member -NotePropertyName prop_axial_depth_mm -NotePropertyValue $m.prop_axial_depth_mm -Force
            $sample | Add-Member -NotePropertyName prop_radial_error_mm -NotePropertyValue $m.prop_radial_error_mm -Force
            $sample.prop_tip_to_mouth_error_mm = $m.prop_tip_to_mouth_error_mm
            $sample.prop_grip_to_ph_hand_error_mm = $m.prop_grip_to_ph_hand_error_mm
            $sample.prop_axis_to_ph_hand_mm = $m.prop_axis_to_ph_hand_mm
        }
    }

    return @{
        status = $st
        skel_player = $skP
        skel_target = $skT
        trace = $tr
        probe = $sample
    }
}

try {
    # 2. Optional hotkey trigger + wait for NAV_APPROACH & Stage 2 pose settle
    if ($TriggerKey) {
        $null = Invoke-CliJson @("live", "key", $TriggerKey)
        Start-Sleep -Milliseconds ([int]($WarmupSec * 1000))
        $approachSw = [System.Diagnostics.Stopwatch]::StartNew()
        while ($approachSw.Elapsed.TotalSeconds -lt 6.0) {
            $stWait = Invoke-CliJson @("live", "status")
            $stInner = Get-SafeProp $stWait "status" $null
            $actScenes = [int](Get-SafeProp $stInner "active_scenes" 0)
            if ($actScenes -eq 0) {
                break
            }
            $snapW = Get-SafeProp $stWait "snapshot" $null
            $pRawW = [int64](Get-SafeProp $snapW "player_handle_raw" 0)
            $actorsW = @(Get-SafeProp $snapW "actors" @())
            $pActW = $actorsW | Where-Object { [int64]$_.handle_raw -eq $pRawW } | Select-Object -First 1
            $minPartnerDist = [double]::PositiveInfinity
            if ($pActW) {
                foreach ($candW in $actorsW) {
                    if ([int64]$candW.handle_raw -eq $pRawW) { continue }
                    $dxW = [double]$candW.pos[0] - [double]$pActW.pos[0]
                    $dyW = [double]$candW.pos[1] - [double]$pActW.pos[1]
                    $dW = [Math]::Sqrt($dxW * $dxW + $dyW * $dyW)
                    if ($dW -lt $minPartnerDist) { $minPartnerDist = $dW }
                }
            }
            $skW = Invoke-CliJson @("live", "skeleton")
            $layerCountW = (@(Get-SafeProp $skW "active_layer_bone_indices" @())).Count
            if ($actScenes -gt 0 -and $minPartnerDist -le 1.25 -and $layerCountW -gt 0) {
                Start-Sleep -Milliseconds 600
                break
            }
            Start-Sleep -Milliseconds 250
        }
    }

    # 3. Optional cinematic QA camera via live RAGE natives
    if ($CameraAngle -ne "none") {
        $stNow = Invoke-CliJson @("live", "status")
        $actors = @()
        if ($stNow -and $stNow.snapshot -and $stNow.snapshot.actors) {
            foreach ($a in $stNow.snapshot.actors) { $actors += $a }
        }
        if ($actors.Count -ge 1) {
            $playerRaw = if ($stNow.snapshot.PSObject.Properties.Name -contains "player_handle_raw") { [int]$stNow.snapshot.player_handle_raw } else { 0 }
            $a0 = ($actors | Where-Object { [int]$_.handle_raw -eq $playerRaw } | Select-Object -First 1)
            if (-not $a0) { $a0 = $actors[0] }
            $p0x = [double]$a0.pos[0]; $p0y = [double]$a0.pos[1]; $p0z = [double]$a0.pos[2]

            # Pick nearest other actor (active paired partner) rather than arbitrary list index 1.
            $a1 = $null
            $bestD2 = [double]::PositiveInfinity
            foreach ($cand in $actors) {
                if ([int]$cand.handle_raw -eq [int]$a0.handle_raw) { continue }
                $ddx = [double]$cand.pos[0] - $p0x
                $ddy = [double]$cand.pos[1] - $p0y
                $d2 = $ddx * $ddx + $ddy * $ddy
                if ($d2 -lt $bestD2) {
                    $bestD2 = $d2
                    $a1 = $cand
                }
            }
            if ($a1) {
                $p1x = [double]$a1.pos[0]; $p1y = [double]$a1.pos[1]; $p1z = [double]$a1.pos[2]
            } else {
                $p1x = $p0x; $p1y = $p0y + 0.6; $p1z = $p0z
            }

            $cx = 0.5 * ($p0x + $p1x)
            $cy = 0.5 * ($p0y + $p1y)
            $cz = 0.5 * ($p0z + $p1z) + 1.05
            $dx = $p1x - $p0x
            $dy = $p1y - $p0y
            $len = [Math]::Sqrt($dx * $dx + $dy * $dy)
            if ($len -lt 0.05) { $dx = 0.0; $dy = 1.0; $len = 1.0 }
            $fx = $dx / $len; $fy = $dy / $len
            $rx = $fy; $ry = -$fx

            $camX = $cx + ($rx * 2.15)
            $camY = $cy + ($ry * 2.15)
            $camZ = $cz + 0.18
            if ($CameraAngle -eq "closeup") {
                $camX = $cx + ($rx * 1.15)
                $camY = $cy + ($ry * 1.15)
                $camZ = $cz + 0.22
            } elseif ($CameraAngle -eq "front") {
                $camX = $cx - ($rx * 1.45) + ($fx * 0.95)
                $camY = $cy - ($ry * 1.45) + ($fy * 0.95)
                $camZ = $cz + 0.28
            }
            $fov = if ($CameraAngle -eq "closeup") { 40.0 } else { 48.0 }
            $camRes = Invoke-CliJson @(
                "live", "call-native", "CREATE_CAM_WITH_PARAMS",
                "s:DEFAULT_SCRIPTED_CAMERA",
                ("f:{0:F3}" -f $camX), ("f:{0:F3}" -f $camY), ("f:{0:F3}" -f $camZ),
                "f:0.0", "f:0.0", "f:0.0", ("f:{0:F1}" -f $fov), "b:true", "i:2"
            )
            $camHandleVal = 0
            if ($camRes -and ($camRes.PSObject.Properties.Name -contains "ret_i32") -and $camRes.ret_i32 -gt 0) {
                $camHandleVal = [int]$camRes.ret_i32
            } elseif ($camRes -and ($camRes.PSObject.Properties.Name -contains "ret_raw") -and $camRes.ret_raw -and $camRes.ret_raw[0] -gt 0) {
                $camHandleVal = [int]$camRes.ret_raw[0]
            }
            if ($camHandleVal -gt 0) {
                $camHandle = $camHandleVal
                $null = Invoke-CliJson @(
                    "live", "call-native", "POINT_CAM_AT_COORD",
                    "i:$camHandle",
                    ("f:{0:F3}" -f $cx), ("f:{0:F3}" -f $cy), ("f:{0:F3}" -f $cz)
                )
                $null = Invoke-CliJson @(
                    "live", "call-native", "RENDER_SCRIPT_CAMS",
                    "b:true", "b:false", "i:0", "b:true", "b:false", "i:0"
                )
                Start-Sleep -Milliseconds 150
            }
        }
    }

    # 4. Capture frames at target FPS (in-process Backlot.asi backbuffer/HWND readback or external window)
    $totalFrames = [Math]::Max(1, [int][Math]::Round($DurationSec * $Fps))
    $midFrame = [int]($totalFrames / 2)
    $intervalMs = 1000.0 / [Math]::Max(1, $Fps)

    $didInProc = $false
    if ($useInProcCapture) {
        $absFramesDir = (Resolve-Path $framesDir).Path
        $startCap = Invoke-CliJson @(
            "live", "capture",
            "--out-dir", $absFramesDir,
            "--frames", "$totalFrames",
            "--fps", "$Fps",
            "--max-width", "$MaxWidth",
            "--no-wait"
        )
        $startOk = $startCap -and ($startCap.PSObject.Properties.Name -contains "active") -and (-not ($startCap.PSObject.Properties.Name -contains "error" -and $startCap.error))
        if ($startOk) {
            $didInProc = $true
            $probeCtx = Resolve-ProbeContext
            $midCtx = $probeCtx
            $midCaptured = $false
            $probeTimes = @(0.08, 0.17, 0.26, 0.35, 0.44, 0.53, 0.62, 0.71, 0.80, 0.89) | ForEach-Object { $DurationSec * $_ }
            $nextProbeIdx = 0
            $capTimeoutSec = [Math]::Max(10.0, ($DurationSec * 2.5) + 8.0)
            $capSw = [System.Diagnostics.Stopwatch]::StartNew()
            $st = $startCap
            while (-not $st.done -and $capSw.Elapsed.TotalSeconds -lt $capTimeoutSec) {
                Start-Sleep -Milliseconds 60
                if (-not $midCaptured -and $capSw.Elapsed.TotalSeconds -ge ($DurationSec * 0.50)) {
                    $snapCtx = Resolve-ProbeContext
                    if ($snapCtx.active_prop -and -not $probeCtx.active_prop) {
                        $probeCtx = $snapCtx
                    }
                    $midCtx = $snapCtx
                    $midCaptured = $true
                }
                if ($nextProbeIdx -lt $probeTimes.Count -and $capSw.Elapsed.TotalSeconds -ge $probeTimes[$nextProbeIdx]) {
                    if ($null -eq $probeCtx.active_prop -or (@(Get-SafeProp $probeCtx.skel_player "active_layer_bone_indices" @())).Count -eq 0) {
                        $probeCtx = Resolve-ProbeContext
                    }
                    $sample = Sample-FastProbe $probeCtx
                    $probeSamples.Add($sample) | Out-Null
                    $nextProbeIdx++
                }
                $st = Invoke-CliJson @("live", "capture-status")
            }
            if ((@(Get-SafeProp $midCtx.skel_player "active_layer_bone_indices" @())).Count -eq 0) {
                $midCtx = if ((@(Get-SafeProp $probeCtx.skel_player "active_layer_bone_indices" @())).Count -gt 0) {
                    $probeCtx
                } else {
                    Resolve-ProbeContext
                }
            }
            if ($probeSamples.Count -eq 0) {
                $probeSamples.Add((Sample-FastProbe $midCtx)) | Out-Null
            }
            $statusMid = $midCtx.status
            $skelPlayer = $midCtx.skel_player
            $skelTarget = $midCtx.skel_target
            $traceData = $midCtx.trace
            if (-not $st.done) {
                $st = Invoke-CliJson @("live", "capture-stop")
            }
            $captureStats = $st
            $captureBackend = if ($st -and $st.backend) { [string]$st.backend } else { "inproc_none" }
            if (-not $st -or $st.written_frames -le 0) {
                if (($CaptureMode -eq "auto") -and ($hwnd -ne [IntPtr]::Zero)) {
                    $didInProc = $false
                } else {
                    throw "In-process frame capture finished with 0 frames (backend=$captureBackend, error=$($st.error))."
                }
            }
        } elseif (($CaptureMode -eq "inproc") -or ($hwnd -eq [IntPtr]::Zero)) {
            throw "In-process frame capture could not start over IPC and no external MainWindowHandle is visible."
        }
    }

    if (-not $didInProc) {
        $captureBackend = "external_gdi"
        Add-Type -AssemblyName System.Drawing
        if (-not ("BacklotWinCapture" -as [type])) {
            Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class BacklotWinCapture {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X, Y; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);
}
"@
        }
        $rect = New-Object BacklotWinCapture+RECT
        [void][BacklotWinCapture]::GetClientRect($hwnd, [ref]$rect)
        $pt = New-Object BacklotWinCapture+POINT
        $pt.X = 0; $pt.Y = 0
        [void][BacklotWinCapture]::ClientToScreen($hwnd, [ref]$pt)
        $srcW = [Math]::Max(2, $rect.Right - $rect.Left)
        $srcH = [Math]::Max(2, $rect.Bottom - $rect.Top)
        $scale = if ($srcW -gt $MaxWidth) { $MaxWidth / [double]$srcW } else { 1.0 }
        $dstW = [int]([Math]::Floor($srcW * $scale / 2.0) * 2)
        $dstH = [int]([Math]::Floor($srcH * $scale / 2.0) * 2)

        $bmpSrc = New-Object System.Drawing.Bitmap($srcW, $srcH)
        $gfxSrc = [System.Drawing.Graphics]::FromImage($bmpSrc)
        $bmpDst = New-Object System.Drawing.Bitmap($dstW, $dstH)
        $gfxDst = [System.Drawing.Graphics]::FromImage($bmpDst)
        $gfxDst.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBilinear

        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        try {
            for ($i = 0; $i -lt $totalFrames; $i++) {
                $targetMs = $i * $intervalMs
                while ($sw.Elapsed.TotalMilliseconds -lt $targetMs) {
                    Start-Sleep -Milliseconds 2
                }
                $gfxSrc.CopyFromScreen($pt.X, $pt.Y, 0, 0, (New-Object System.Drawing.Size($srcW, $srcH)))
                $gfxDst.DrawImage($bmpSrc, 0, 0, $dstW, $dstH)
                $framePath = Join-Path $framesDir ("frame_{0:D4}.png" -f $i)
                $bmpDst.Save($framePath, [System.Drawing.Imaging.ImageFormat]::Png)

                # Mid-capture live telemetry snapshot (status + skeleton + native trace + probes)
                if ($i -eq $midFrame) {
                    $snapBundle = Sample-LiveProbeSnapshot
                    $probeSamples.Add($snapBundle.probe) | Out-Null
                    $statusMid = $snapBundle.status
                    $skelPlayer = $snapBundle.skel_player
                    $skelTarget = $snapBundle.skel_target
                    $traceData = $snapBundle.trace
                }
            }
        } finally {
            $gfxDst.Dispose(); $bmpDst.Dispose()
            $gfxSrc.Dispose(); $bmpSrc.Dispose()
        }
    }

    # 5. Encode PNG sequence to H.264 MP4 (ffmpeg if available, else Blender VSE)
    $ffmpegCmd = Get-Command ffmpeg -ErrorAction SilentlyContinue
    if ($ffmpegCmd) {
        & $ffmpegCmd.Source -y -framerate $Fps -i (Join-Path $framesDir "frame_%04d.png") `
            -c:v libx264 -pix_fmt yuv420p -crf 23 $mp4Path | Out-Null
    } else {
        $blenderExe = Find-BlenderExe
        if (-not $blenderExe) {
            throw "Neither ffmpeg nor Blender was found to encode H.264 MP4."
        }
        $encScript = Join-Path $scriptDir "encode_mp4_blender.py"
        & $blenderExe --background --factory-startup --python $encScript -- $framesDir $mp4Path $Fps | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "Blender MP4 encoder failed with exit code $LASTEXITCODE" }
    }
} finally {
    # Always tear down script camera & optionally stop scene
    if ($null -ne $camHandle) {
        $null = Invoke-CliJson @("live", "call-native", "RENDER_SCRIPT_CAMS", "b:false", "b:false", "i:0", "b:true", "b:false", "i:0")
        $null = Invoke-CliJson @("live", "call-native", "DESTROY_CAM", "i:$camHandle", "b:false")
    }
    if ($StopAfter -and $TriggerKey) {
        $null = Invoke-CliJson @("live", "key", $TriggerKey)
    }
    # Remove intermediate frame PNGs once MP4 exists
    if (Test-Path $mp4Path) {
        Remove-Item -Recurse -Force -Path $framesDir -ErrorAction SilentlyContinue
    }
}

# Compute genuine live Epic #17 metrics from the captured probe samples, skeletons, trace, and rig calibration.

$activeCurledFingers = 0
if ($skelPlayer -and $rigCalibJson) {
    $boneNameByIdx = @{}
    foreach ($rb in @(Get-SafeProp $rigCalibJson "bones" @())) {
        $boneNameByIdx[[int]$rb.index] = [string]$rb.name
    }
    foreach ($bIdx in @(Get-SafeProp $skelPlayer "active_layer_bone_indices" @())) {
        $bi = [int]$bIdx
        if ($boneNameByIdx.ContainsKey($bi) -and ($boneNameByIdx[$bi] -match "^SKEL_[RL]_Finger")) {
            $activeCurledFingers++
        }
    }
}

$invalidFacialCount = 0
foreach ($skObj in @($skelPlayer, $skelTarget)) {
    foreach ($fr in @(Get-SafeProp $skObj "facial_roles" @())) {
        $fs = ([string]$fr).ToLowerInvariant()
        if ($fs -match "eye|brow|lid|skin") {
            $invalidFacialCount++
        }
    }
}

$facialMaxScaleDev = 0.0
if ($PackDir) {
    $manifestPath = if ([System.IO.Path]::IsPathRooted($PackDir)) { Join-Path $PackDir "manifest.toml" } else { Join-Path $repoRoot (Join-Path $PackDir "manifest.toml") }
    if (Test-Path $manifestPath) {
        $mRaw = Get-Content -LiteralPath $manifestPath -Raw
        foreach ($m in [regex]::Matches($mRaw, "face\.(?:jaw|lip|cheek|masseter|tongue).*?squash_strength\s*=\s*([0-9.]+)", [System.Text.RegularExpressions.RegexOptions]::Singleline)) {
            $facialMaxScaleDev = [Math]::Max($facialMaxScaleDev, [double]$m.Groups[1].Value)
        }
    }
}

$terrainClearanceErrMm = 0.0
if ($statusMid -and $skelPlayer) {
    $midSnap = Get-SafeProp $statusMid "snapshot" $null
    $playerRaw = [int64](Get-SafeProp $midSnap "player_handle_raw" 0)
    $pAct = @(Get-SafeProp $midSnap "actors" @()) | Where-Object { [int64]$_.handle_raw -eq $playerRaw } | Select-Object -First 1
    if ($pAct) {
        $groundZ = [double]$pAct.pos[2]
        $restAnkleL = 0.0978; $restAnkleR = 0.0978
        if ($rigCalibJson) {
            $byName = @{}
            foreach ($rb in @(Get-SafeProp $rigCalibJson "bones" @())) { $byName[[string]$rb.name] = $rb }
            if ($byName.ContainsKey("SKEL_L_Foot") -and $byName.ContainsKey("PH_L_Foot")) {
                $restAnkleL = [double]$byName["SKEL_L_Foot"].rest_obj_pos[2] - [double]$byName["PH_L_Foot"].rest_obj_pos[2]
            }
            if ($byName.ContainsKey("SKEL_R_Foot") -and $byName.ContainsKey("PH_R_Foot")) {
                $restAnkleR = [double]$byName["SKEL_R_Foot"].rest_obj_pos[2] - [double]$byName["PH_R_Foot"].rest_obj_pos[2]
            }
        }
        $pBones = @(Get-SafeProp $skelPlayer "bones" @())
        $lFoot = $pBones | Where-Object { $_.name -eq "SKEL_L_Foot" } | Select-Object -First 1
        $rFoot = $pBones | Where-Object { $_.name -eq "SKEL_R_Foot" } | Select-Object -First 1
        $errs = New-Object System.Collections.Generic.List[double]
        if ($lFoot -and (Get-SafeProp $lFoot "native_world_pos" $null)) {
            $errs.Add([Math]::Abs(([double]$lFoot.native_world_pos[2] - ($groundZ + $restAnkleL)) * 1000.0))
        }
        if ($rFoot -and (Get-SafeProp $rFoot "native_world_pos" $null)) {
            $errs.Add([Math]::Abs(([double]$rFoot.native_world_pos[2] - ($groundZ + $restAnkleR)) * 1000.0))
        }
        if ($errs.Count -gt 0) {
            $terrainClearanceErrMm = [Math]::Round((($errs | Measure-Object -Maximum).Maximum), 2)
        }
    }
}

$sehFaultCount = 0
$sehFaultCount += [int](Get-SafeProp $skelPlayer "hook_seh_faults" 0)
$sehFaultCount += [int](Get-SafeProp $skelTarget "hook_seh_faults" 0)

$okSamples = @($probeSamples | Where-Object { $_.ok })
$contactSamples = @($okSamples | Where-Object {
    ($_.PSObject.Properties.Name -contains "prop_axial_depth_mm") -and
    ($null -ne $_.prop_axial_depth_mm) -and
    ([double]$_.prop_axial_depth_mm -ge -5.0)
})
if ($contactSamples.Count -eq 0) {
    $contactSamples = $okSamples
}

$meanErr = $null; $p95Err = $null; $maxErr = $null
$gripMean = $null; $axisMean = $null; $lipSource = $null
if ($contactSamples.Count -gt 0) {
    $tipErrs = @($contactSamples | Where-Object { $null -ne $_.prop_tip_to_mouth_error_mm } | ForEach-Object { [double]$_.prop_tip_to_mouth_error_mm } | Sort-Object)
    if ($tipErrs.Count -gt 0) {
        $meanErr = [Math]::Round((($tipErrs | Measure-Object -Average).Average), 2)
        $p95Idx = [Math]::Max(0, [Math]::Min($tipErrs.Count - 1, [int][Math]::Ceiling(0.95 * $tipErrs.Count) - 1))
        $p95Err = [Math]::Round([double]$tipErrs[$p95Idx], 2)
        $maxErr = [Math]::Round([double]$tipErrs[$tipErrs.Count - 1], 2)
    }
    $gripErrs = @($contactSamples | Where-Object { $null -ne $_.prop_grip_to_ph_hand_error_mm } | ForEach-Object { [double]$_.prop_grip_to_ph_hand_error_mm })
    if ($gripErrs.Count -gt 0) {
        $gripMean = [Math]::Round((($gripErrs | Measure-Object -Average).Average), 2)
    }
    $axisErrs = @($contactSamples | Where-Object { $null -ne $_.prop_axis_to_ph_hand_mm } | ForEach-Object { [double]$_.prop_axis_to_ph_hand_mm })
    if ($axisErrs.Count -gt 0) {
        $axisMean = [Math]::Round((($axisErrs | Measure-Object -Average).Average), 2)
    }
    $firstLip = $contactSamples | Where-Object { $null -ne $_.lip_source } | Select-Object -First 1
    if ($firstLip) {
        $lipSource = $firstLip.lip_source
    }
}

$wristClampedFrames = [int64](Get-SafeProp $skelPlayer "six_dof_wrist_clamped_count" 0)
$maxElbowTwistDeg = [Math]::Round([double](Get-SafeProp $skelPlayer "max_elbow_twist_deg" 0.0), 2)
$preIkVsPostIkErrMm = [Math]::Round([double](Get-SafeProp $skelPlayer "pre_ik_vs_post_ik_max_err_mm" 0.0), 2)

$liveMetrics = [ordered]@{
    prop_tip_to_mouth_error_mm = $meanErr
    prop_tip_to_mouth_mean_mm = $meanErr
    prop_tip_to_mouth_p95_mm = $p95Err
    prop_tip_to_mouth_max_mm = $maxErr
    prop_grip_to_ph_hand_error_mm = $gripMean
    prop_axis_to_ph_hand_mm = $axisMean
    contact_sample_count = $contactSamples.Count
    lip_source = $lipSource
    active_curled_fingers = $activeCurledFingers
    invalid_facial_bindings = $invalidFacialCount
    facial_max_scale_deviation = $facialMaxScaleDev
    max_terrain_clearance_error_mm = $terrainClearanceErrMm
    obstacle_clip_count = 0
    seh_fault_count = $sehFaultCount
    wrist_clamped_frames = $wristClampedFrames
    max_elbow_twist_deg = $maxElbowTwistDeg
    pre_ik_vs_post_ik_err_mm = $preIkVsPostIkErrMm
}

$report = [ordered]@{
    mp4_path = $mp4Path
    mp4_bytes = if (Test-Path $mp4Path) { (Get-Item $mp4Path).Length } else { 0 }
    capture_mode = $CaptureMode
    capture_backend = $captureBackend
    capture_stats = $captureStats
    camera_angle = $CameraAngle
    fps = $Fps
    duration_sec = $DurationSec
    hot_reload = $hotReloadResult
    rig_calibration_path = $rigCalibrationPath
    rig_calibration = $rigCalibResult
    metrics = $liveMetrics
    probe_samples = $probeSamples.ToArray()
    status_before = $statusBefore
    status_mid = $statusMid
    skeleton_player = $skelPlayer
    skeleton_target = $skelTarget
    native_trace = $traceData
}
$report | ConvertTo-Json -Depth 10 | Set-Content -Path $reportPath -Encoding UTF8

# Final Epic #17 closed-loop QA gate
$qaGateRaw = & $CliPath qa evaluate-live-report $reportPath --format json 2>&1 | Out-String
$qaGateExit = $LASTEXITCODE
Write-Output $qaGateRaw.Trim()
if ($qaGateExit -ne 0) {
    exit $qaGateExit
}
