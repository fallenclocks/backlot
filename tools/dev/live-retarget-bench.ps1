<#
.SYNOPSIS
  Deterministic single-session multi-body live retargeting test bench for Backlot.
  Assumes the game is already running in Story Mode and the 30-probe single-player
  safety gate is confirmed. Never auto-launches the game or modifies game archives.

.DESCRIPTION
  Captures one fixed stage anchor (player position + heading), then iterates across
  multiple vanilla NPC presets in a single session without restarting the game:
    1. Verifies IPC health and `single_player_safe` (aborts immediately if unconfirmed).
    2. Optionally syncs `-PackDir` and runs `backlot-cli live reload` once.
    3. Captures the fixed stage anchor via `backlot-cli live reset-stage`.
    4. For each preset (in a `try/finally` block so teardown always runs):
       - snaps player back to the captured stage anchor,
       - spawns and waits for the AI-locked preset test actor,
       - starts `-SceneId` with `--actors <player>,<npc>`,
       - runs `.agents/skills/backlot-visual-qa/scripts/game_visual_qa.ps1` (no redundant hot-reload),
       - stops the scene, verifies `active_scenes == 0` and zero leaked leases,
       - removes the test actor.
    5. Emits `<OutDir>/bench_summary.json` and `<OutDir>/bench_summary.md`.
#>
[CmdletBinding()]
param(
    [string]$PackDir = "",

    [Parameter(Mandatory = $true)]
    [string]$SceneId,

    [string[]]$Presets = @(
        "female_default",
        "male_default",
        "female_heavy",
        "male_heavy",
        "male_broad",
        "female_slender"
    ),

    [string]$OutDir = "",

    [ValidateSet("none", "side", "closeup", "front")]
    [string]$CameraAngle = "side",

    [double]$DurationSec = 5,
    [int]$Fps = 15,
    [switch]$HotReload,

    [string]$GameRoot = "C:\Program Files (x86)\Steam\steamapps\common\Red Dead Redemption 2",
    [string]$ProcessName = "RDR2",
    [string]$CliPath = "",
    [int]$Port = 7879,
    [int]$OutfitPreset = 0,
    [double]$DistanceM = 1.8,
    [int]$SpawnWaitSec = 10,
    [ValidateSet("auto", "inproc", "window")]
    [string]$CaptureMode = "auto"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $scriptDir "..\..")).Path
$visualQaScript = Join-Path $repoRoot ".agents\skills\backlot-visual-qa\scripts\game_visual_qa.ps1"
$inv = [System.Globalization.CultureInfo]::InvariantCulture

if (-not (Test-Path $visualQaScript)) {
    throw "Visual QA script not found at: $visualQaScript"
}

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

if (-not $CliPath -or -not (Test-Path $CliPath)) {
    throw "backlot-cli.exe not found; build it first or pass -CliPath"
}

if (-not $OutDir) {
    $stamp = (Get-Date).ToString("yyyyMMdd-HHmmss", $inv)
    $OutDir = Join-Path $repoRoot (".cache\live-retarget-bench\$stamp")
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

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

function Invoke-CliJson {
    param([string[]]$CliArgs)
    $raw = & $CliPath @CliArgs --port $Port --format json 2>&1 | Out-String
    $code = $LASTEXITCODE
    $parsed = $null
    try {
        if ($raw.Trim()) {
            $parsed = $raw | ConvertFrom-Json
        }
    } catch {
        $parsed = $null
    }
    return [pscustomobject]@{
        exit_code = $code
        ok        = ($code -eq 0)
        data      = $parsed
        raw       = $raw.Trim()
    }
}

function Invoke-RawIpcJson {
    param([string]$RequestJson, [int]$TimeoutMs = 2000)
    $client = $null
    try {
        $client = New-Object System.Net.Sockets.TcpClient
        $async = $client.BeginConnect("127.0.0.1", $Port, $null, $null)
        if (-not $async.AsyncWaitHandle.WaitOne($TimeoutMs, $false)) {
            return $null
        }
        $client.EndConnect($async)
        $client.ReceiveTimeout = $TimeoutMs
        $client.SendTimeout = $TimeoutMs
        $stream = $client.GetStream()
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($RequestJson + "`n")
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Flush()
        $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
        $line = $reader.ReadLine()
        if (-not $line) { return $null }
        return ($line | ConvertFrom-Json)
    } catch {
        return $null
    } finally {
        if ($null -ne $client) { $client.Dispose() }
    }
}

function Wait-CleanTeardown {
    param([double]$TimeoutSec = 4.0)
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    $lastActiveScenes = -1
    $lastLeaseCount = -1
    while ($true) {
        $stRes = Invoke-CliJson @("live", "status")
        if ($stRes.ok -and $null -ne $stRes.data) {
            $stObj = Get-SafeProp $stRes.data "status" $null
            $lastActiveScenes = [int](Get-SafeProp $stObj "active_scenes" -1)
        }
        $tel = Invoke-RawIpcJson '{"op":"get_live_telemetry"}'
        if ($null -ne $tel -and (Get-SafeProp $tel "kind" "") -eq "live_telemetry") {
            $leases = @(Get-SafeProp $tel "leases" @())
            $lastLeaseCount = $leases.Count
        }
        if ($lastActiveScenes -eq 0 -and $lastLeaseCount -eq 0) {
            return [ordered]@{
                clean         = $true
                active_scenes = 0
                leaked_leases = 0
            }
        }
        if ((Get-Date) -ge $deadline) {
            return [ordered]@{
                clean         = $false
                active_scenes = $lastActiveScenes
                leaked_leases = $lastLeaseCount
            }
        }
        Start-Sleep -Milliseconds 150
    }
}

# ---------------------------------------------------------------------------
# 1. Verify IPC health and confirmed single-player safety gate (fail closed)
# ---------------------------------------------------------------------------
$initialStatusRes = Invoke-CliJson @("live", "status")
if (-not $initialStatusRes.ok -or $null -eq $initialStatusRes.data) {
    throw "IPC unreachable on 127.0.0.1:$Port. Launch Story Mode and wait for tick-30 safety confirmation before running this bench. Detail: $($initialStatusRes.raw)"
}
$initialStatus = Get-SafeProp $initialStatusRes.data "status" $null
$attached = [bool](Get-SafeProp $initialStatus "attached" $false)
$spSafe = [bool](Get-SafeProp $initialStatus "single_player_safe" $false)
if (-not $attached -or -not $spSafe) {
    throw "Single-player safety gate is not confirmed (attached=$attached, single_player_safe=$spSafe). Aborting bench immediately."
}

# ---------------------------------------------------------------------------
# 2. Optional pack sync + single live hot-reload before the preset loop
# ---------------------------------------------------------------------------
$hotReloadInfo = [ordered]@{
    requested = [bool]$HotReload
    performed = $false
    ok        = $true
    detail    = "skipped"
}
if ($HotReload) {
    if ($PackDir) {
        $srcPack = if ([System.IO.Path]::IsPathRooted($PackDir)) { $PackDir } else { Join-Path $repoRoot $PackDir }
        if (-not (Test-Path $srcPack)) {
            throw "PackDir not found: $srcPack"
        }
        $packFolderName = Split-Path -Leaf $srcPack
        $dstPack = Join-Path $GameRoot "Backlot\packs\$packFolderName"
        New-Item -ItemType Directory -Force -Path $dstPack | Out-Null
        Copy-Item -Path (Join-Path $srcPack "*") -Destination $dstPack -Recurse -Force
    }
    $reloadRes = Invoke-CliJson @("live", "reload")
    $hotReloadInfo.performed = $true
    $hotReloadInfo.ok = $reloadRes.ok
    $hotReloadInfo.detail = if ($reloadRes.data) { [string](Get-SafeProp $reloadRes.data "message" $reloadRes.raw) } else { $reloadRes.raw }
    if (-not $reloadRes.ok) {
        throw "Pack hot-reload failed: $($hotReloadInfo.detail)"
    }
}

# ---------------------------------------------------------------------------
# 3. Capture fixed player stage anchor once for the entire bench session
# ---------------------------------------------------------------------------
$anchorRes = Invoke-CliJson @("live", "reset-stage")
if (-not $anchorRes.ok -or $null -eq $anchorRes.data -or -not [bool](Get-SafeProp $anchorRes.data "ok" $false)) {
    throw "Failed to capture initial bench stage anchor: $($anchorRes.raw)"
}
$anchorPos = @(Get-SafeProp $anchorRes.data "anchor_pos" @())
$anchorHeading = [double](Get-SafeProp $anchorRes.data "anchor_heading_deg" 0.0)
if ($anchorPos.Count -ne 3) {
    throw "reset-stage returned invalid anchor_pos: $($anchorRes.raw)"
}
$anchorPosCsv = "{0},{1},{2}" -f `
    ([double]$anchorPos[0]).ToString("F4", $inv), `
    ([double]$anchorPos[1]).ToString("F4", $inv), `
    ([double]$anchorPos[2]).ToString("F4", $inv)
$anchorHeadingStr = $anchorHeading.ToString("F3", $inv)
$distStr = $DistanceM.ToString("F3", $inv)

# ---------------------------------------------------------------------------
# 4. Run each preset pass with guaranteed try/finally teardown
# ---------------------------------------------------------------------------
$results = New-Object System.Collections.Generic.List[object]

foreach ($preset in $Presets) {
    $presetSafeName = ($preset -replace '[^A-Za-z0-9._-]', '_')
    $presetDir = Join-Path $OutDir $presetSafeName
    New-Item -ItemType Directory -Force -Path $presetDir | Out-Null

    $entry = [ordered]@{
        preset              = $preset
        preset_dir_name     = $presetSafeName
        ok                  = $false
        stage_reset_ok      = $false
        spawn_ok            = $false
        spawn_state         = "not_run"
        npc_handle_raw      = $null
        player_handle_raw   = $null
        scene_start_ok      = $false
        scene_start_message = ""
        qa_exit_code        = $null
        scene_stop_ok       = $false
        teardown_clean      = $false
        active_scenes_after = -1
        leaked_leases_after = -1
        remove_ok           = $false
        mp4_path            = (Join-Path $presetDir "game_capture.mp4")
        qa_report_path      = (Join-Path $presetDir "game_qa_report.json")
        rig_calib_path      = (Join-Path $presetDir "rig_calibration.json")
        metrics             = $null
        error               = $null
    }

    try {
        # 4a. Reset player to fixed stage anchor
        $resetRes = Invoke-CliJson @("live", "reset-stage", "--pos", $anchorPosCsv, "--heading", $anchorHeadingStr)
        $entry.stage_reset_ok = ($resetRes.ok -and [bool](Get-SafeProp $resetRes.data "ok" $false))
        if (-not $entry.stage_reset_ok) {
            throw "reset-stage failed for preset '$preset': $($resetRes.raw)"
        }

        # 4b. Spawn and wait for AI-locked preset test actor
        $spawnArgs = @(
            "live", "test-actor", "spawn",
            "--preset", $preset,
            "--outfit", "$OutfitPreset",
            "--distance", $distStr,
            "--wait-sec", "$SpawnWaitSec"
        )
        $spawnRes = Invoke-CliJson $spawnArgs
        $entry.spawn_state = [string](Get-SafeProp $spawnRes.data "state" "error")
        $npcRaw = Get-SafeProp $spawnRes.data "handle_raw" $null
        $entry.npc_handle_raw = $npcRaw
        $entry.spawn_ok = ($spawnRes.ok -and $entry.spawn_state -eq "ready" -and $null -ne $npcRaw)
        if (-not $entry.spawn_ok) {
            throw "test-actor spawn failed for preset '$preset': $($spawnRes.raw)"
        }

        # 4c. Start scene binding [player, npc]
        $preStartStatus = Invoke-CliJson @("live", "status")
        $snapObj = Get-SafeProp $preStartStatus.data "snapshot" $null
        $playerRaw = [int64](Get-SafeProp $snapObj "player_handle_raw" 0)
        $entry.player_handle_raw = $playerRaw
        if ($playerRaw -le 0) {
            throw "Could not resolve live player_handle_raw before starting scene '$SceneId'."
        }

        $startRes = Invoke-CliJson @("live", "start-scene", $SceneId, "--actors", "$playerRaw,$npcRaw")
        $entry.scene_start_ok = ($startRes.ok -and [bool](Get-SafeProp $startRes.data "ok" $false))
        $entry.scene_start_message = if ($startRes.data) { [string](Get-SafeProp $startRes.data "message" $startRes.raw) } else { $startRes.raw }
        if (-not $entry.scene_start_ok) {
            throw "start-scene '$SceneId' failed for preset '$preset': $($entry.scene_start_message)"
        }

        # 4d. Capture MP4 & live skeleton/contact telemetry via game_visual_qa.ps1 (no redundant -HotReload)
        $qaParams = @{
            OutDir      = $presetDir
            GameRoot    = $GameRoot
            ProcessName = $ProcessName
            CliPath     = $CliPath
            Port        = $Port
            CameraAngle = $CameraAngle
            DurationSec = $DurationSec
            Fps         = $Fps
            CaptureMode = $CaptureMode
        }
        if ($PackDir) {
            $qaParams["PackDir"] = $PackDir
        }
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $visualQaScript @qaParams | Out-Null
            $entry.qa_exit_code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
    } catch {
        $entry.error = $_.Exception.Message
    } finally {
        # 4e. Always stop scene, verify clean teardown (0 scenes, 0 leases), and remove test actor
        $stopRes = Invoke-CliJson @("live", "stop-scene")
        $entry.scene_stop_ok = ($stopRes.ok -and [bool](Get-SafeProp $stopRes.data "ok" $false))

        $td = Wait-CleanTeardown -TimeoutSec 4.0
        $entry.teardown_clean = [bool]$td.clean
        $entry.active_scenes_after = [int]$td.active_scenes
        $entry.leaked_leases_after = [int]$td.leaked_leases

        $remRes = Invoke-CliJson @("live", "test-actor", "remove")
        $entry.remove_ok = ($remRes.ok -and [bool](Get-SafeProp $remRes.data "ok" $false))
    }

    if (Test-Path $entry.qa_report_path) {
        try {
            $qaJson = Get-Content -LiteralPath $entry.qa_report_path -Raw | ConvertFrom-Json
            $entry.metrics = Get-SafeProp $qaJson "metrics" $null
        } catch {
            $entry.metrics = $null
        }
    }

    $entry.ok = (
        $null -eq $entry.error -and
        $entry.stage_reset_ok -and
        $entry.spawn_ok -and
        $entry.scene_start_ok -and
        $entry.scene_stop_ok -and
        $entry.teardown_clean -and
        $entry.remove_ok -and
        ($entry.qa_exit_code -eq 0)
    )
    $results.Add([pscustomobject]$entry) | Out-Null
}

# ---------------------------------------------------------------------------
# 5. Emit bench_summary.json and bench_summary.md
# ---------------------------------------------------------------------------
$failedCount = @($results | Where-Object { -not $_.ok }).Count
$passedCount = @($results | Where-Object { $_.ok }).Count
$allPassed = ($results.Count -gt 0) -and ($failedCount -eq 0)
$summary = [ordered]@{
    scene_id       = $SceneId
    pack_dir       = $PackDir
    out_dir        = $OutDir
    camera_angle   = $CameraAngle
    duration_sec   = $DurationSec
    fps            = $Fps
    hot_reload     = $hotReloadInfo
    stage_anchor   = [ordered]@{
        pos         = $anchorPos
        heading_deg = $anchorHeading
    }
    all_passed     = $allPassed
    preset_count   = $results.Count
    passed_count   = $passedCount
    presets        = $results.ToArray()
}

$summaryJsonPath = Join-Path $OutDir "bench_summary.json"
$summaryMdPath = Join-Path $OutDir "bench_summary.md"
$summary | ConvertTo-Json -Depth 10 | Set-Content -Path $summaryJsonPath -Encoding UTF8

$mdLines = New-Object System.Collections.Generic.List[string]
$mdLines.Add("# Live Multi-Body Retargeting Bench Summary") | Out-Null
$mdLines.Add("") | Out-Null
$mdLines.Add("- **Scene:** ``$SceneId``") | Out-Null
$mdLines.Add("- **Stage Anchor:** ``[$anchorPosCsv]`` | Heading: ``$anchorHeadingStr deg``") | Out-Null
$mdLines.Add("- **Camera / Capture:** ``$CameraAngle`` | ``${DurationSec}s`` @ ``${Fps} fps``") | Out-Null
$mdLines.Add("- **Passed:** ``$($summary.passed_count)/$($summary.preset_count)``") | Out-Null
$mdLines.Add("") | Out-Null
$mdLines.Add("| Preset | Pass | Spawn | Start/Stop | Teardown (scenes/leases) | Remove | Tip-Mouth (mm) | SEH Faults | QA Report | MP4 |") | Out-Null
$mdLines.Add("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :--- |") | Out-Null

foreach ($r in $results) {
    $passTxt = if ($r.ok) { "PASS" } else { "FAIL" }
    $spawnTxt = if ($r.spawn_ok) { "ok (#$($r.npc_handle_raw))" } else { "fail ($($r.spawn_state))" }
    $sceneTxt = "$(if ($r.scene_start_ok) { 'start:ok' } else { 'start:fail' }) / $(if ($r.scene_stop_ok) { 'stop:ok' } else { 'stop:fail' })"
    $tdTxt = if ($r.teardown_clean) { "clean (0/0)" } else { "LEAK ($($r.active_scenes_after)/$($r.leaked_leases_after))" }
    $remTxt = if ($r.remove_ok) { "ok" } else { "fail" }
    $tipMm = if ($null -ne $r.metrics -and $null -ne (Get-SafeProp $r.metrics "prop_tip_to_mouth_error_mm" $null)) {
        [string](Get-SafeProp $r.metrics "prop_tip_to_mouth_error_mm" "-")
    } else { "-" }
    $seh = if ($null -ne $r.metrics -and $null -ne (Get-SafeProp $r.metrics "seh_fault_count" $null)) {
        [string](Get-SafeProp $r.metrics "seh_fault_count" "-")
    } else { "-" }
    $repCell = if (Test-Path $r.qa_report_path) { "``$($r.preset_dir_name)/game_qa_report.json``" } else { "-" }
    $mp4Cell = if (Test-Path $r.mp4_path) { "``$($r.preset_dir_name)/game_capture.mp4``" } else { "-" }
    $mdLines.Add("| ``$($r.preset)`` | $passTxt | $spawnTxt | $sceneTxt | $tdTxt | $remTxt | $tipMm | $seh | $repCell | $mp4Cell |") | Out-Null
}

$mdLines -join "`r`n" | Set-Content -Path $summaryMdPath -Encoding UTF8

Write-Output "Bench summary written to: $summaryJsonPath"
Write-Output "Bench markdown written to: $summaryMdPath"

if (-not $allPassed) {
    exit 1
}
exit 0
