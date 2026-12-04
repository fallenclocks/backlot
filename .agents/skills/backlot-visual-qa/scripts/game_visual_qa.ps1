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

    $summary = [ordered]@{
        dry_run = $true
        ok = ($passOk -and $failRejected)
        cli_path = $CliPath
        qa_smoke_pass_exit_code = $passCode
        qa_smoke_fail_exit_code = $failCode
        ffmpeg = if ($ffmpegCmd) { $ffmpegCmd.Source } else { $null }
        blender_encoder = $blenderExe
        game_running = [bool](Get-Process -Name $ProcessName -ErrorAction SilentlyContinue)
        out_mp4 = $mp4Path
        report_path = $reportPath
        rig_calibration_path = $rigCalibrationPath
    }
    $summary | ConvertTo-Json -Depth 6
    if (-not ($passOk -and $failRejected)) {
        Write-Error "DryRun QA smoke check failed: pass_code=$passCode fail_code=$failCode`npass=$passOut`nfail=$failOut"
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

$camHandle = $null
$captureBackend = ""
$captureStats = $null
$statusBefore = Invoke-CliJson @("live", "status")
$statusMid = $null
$skelPlayer = $null
$skelTarget = $null
$traceData = $null

try {
    # 2. Optional hotkey trigger
    if ($TriggerKey) {
        $null = Invoke-CliJson @("live", "key", $TriggerKey)
        Start-Sleep -Milliseconds ([int]($WarmupSec * 1000))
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
            $midTaken = $false
            $capTimeoutSec = [Math]::Max(10.0, ($DurationSec * 2.5) + 8.0)
            $capSw = [System.Diagnostics.Stopwatch]::StartNew()
            $st = $startCap
            while (-not $st.done -and $capSw.Elapsed.TotalSeconds -lt $capTimeoutSec) {
                Start-Sleep -Milliseconds 120
                if (-not $midTaken -and ($capSw.Elapsed.TotalSeconds -ge ($DurationSec * 0.5) -or $st.captured_frames -ge $midFrame)) {
                    $midTaken = $true
                    $statusMid = Invoke-CliJson @("live", "status")
                    $skelPlayer = Invoke-CliJson @("live", "skeleton")
                    if ($statusMid -and $statusMid.snapshot -and $statusMid.snapshot.focused_handle_raw -gt 0) {
                        $foc = $statusMid.snapshot.focused_handle_raw
                        $skelTarget = Invoke-CliJson @("live", "skeleton", "--actor", "$foc")
                    }
                    $traceData = Invoke-CliJson @("live", "trace", "--limit", "48")
                }
                $st = Invoke-CliJson @("live", "capture-status")
            }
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

                # Mid-capture live telemetry snapshot (status + skeleton + native trace)
                if ($i -eq $midFrame) {
                    $statusMid = Invoke-CliJson @("live", "status")
                    $skelPlayer = Invoke-CliJson @("live", "skeleton")
                    if ($statusMid -and $statusMid.snapshot -and $statusMid.snapshot.focused_handle_raw -gt 0) {
                        $foc = $statusMid.snapshot.focused_handle_raw
                        $skelTarget = Invoke-CliJson @("live", "skeleton", "--actor", "$foc")
                    }
                    $traceData = Invoke-CliJson @("live", "trace", "--limit", "48")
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

$rigCalibResult = Invoke-CliJson @("live", "export-rig-calibration", "--out", $rigCalibrationPath)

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
