# Compare a paired reach across builds

Two actors raise opposite hands and hold their palms together. The independent audit checks six head poses, four planted feet and a maximum 20 mm gap between palm markers from 1.6 to 2.4 seconds. This exercise is **offline-only**.

## Bake the reach

Start PowerShell in the repository root with a current `backlot-cli` on PATH. Keep the same session for both runs. The commands create a fresh temporary directory and leave the source files untouched.

```powershell
$ErrorActionPreference = 'Stop'
$exercise = (Resolve-Path './tools/dev/paired-reach').Path
$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
backlot-cli new pair hello --dir $work
if ($LASTEXITCODE -ne 0) { throw 'Pair generation failed' }
$pack = Join-Path $work 'hello'
$manifest = Join-Path $pack 'manifest.toml'
$stock = [IO.File]::ReadAllText($manifest)
foreach ($role in 'initiator','target') {
    $keys = Join-Path $pack "keys/$role.toml"
    Copy-Item -LiteralPath (Join-Path $exercise "keys/$role.toml") -Destination $keys
    $clip = Join-Path $pack "clips/turn_and_nod_$role.bclip"
    backlot-cli key-clip $clip --keys $keys --out $clip
    if ($LASTEXITCODE -ne 0) { throw "Could not bake $role" }
}
$checks = Join-Path $exercise 'expectations.toml'
Write-Output $work
backlot-cli audit $pack --expect $checks --review (Join-Path $work 'before.html') --matrix full --fps 60
```

Expect a nonzero exit and `E1009`. Open `before.html` in the printed directory and select the right-hand to left-hand contact check. In the baseline run, 3 of 25 ordered pairs passed, including the matched 5 ft 10 in pair. The 5 ft 0 in initiator and 6 ft 5 in target had a gap of about 344 mm. Several pairs also showed overlap between collision proxies.

## Enable one bounded correction

The fragment adds one `paired_hands` table to the generated schema v2 `shared_origin` node. It requests a 1.1 s blend on each side of the hold and limits correction to 0.22 m. The following block checks that the stock manifest is unchanged and appends UTF-8 without a byte order mark.

```powershell
if ([IO.File]::ReadAllText($manifest) -cne $stock -or $stock -match 'paired_hands') {
    throw 'Expected the unchanged starter manifest. Start again in a fresh directory.'
}
$fragment = [IO.File]::ReadAllText((Join-Path $exercise 'paired-hands.toml'))
$utf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::AppendAllText($manifest, [Environment]::NewLine + $fragment, $utf8)
backlot-cli audit $pack --expect $checks --review (Join-Path $work 'after.html') --matrix full --fps 60
```

## Compare the reach

Open `after.html`, choose **Open reference** and select `before.html` locally. Pick the same ordered builds to see the earlier pose as a ghost. The overlay matches the nearest positive clip time. The two peak labels may refer to different times.

Choose build pair 05 in the full matrix to compare a 5 ft 0 in initiator with a 6 ft 5 in target. Correction starts at 0.5 s and ends at 3.5 s. Follow the initiator’s 35° head turn at 1 s, then select the right-hand to left-hand contact check to inspect the worst gap during the hold. Check each foot against its 5 mm drift limit and inspect overlap warnings during approach and release. Keep the expectations fixed across runs.

The 1.1 s blend passed all 25 pairs at 60 Hz in both the default and `--stage1-ik` offline audits. With a 0.45 s blend, the palms met during every hold, but larger builds still collided during approach or release.
