# Local Skyrim pair preview

Use ordinary Python 3.11+ with NumPy and SciPy. Supply a trusted local decoder
directory containing `anim_skyrim.py` as for `import_hkx.py`, two matching XP32
HKX reference skeletons and a trusted local OStim ZIP. The decoder executes
Python code. Never use a decoder from the animation archive.

From the repository root in PowerShell, set `$zip`, `$male`, `$female` and
`$decoder` to your private paths. Choose the exact JSON member and zero-based
speed from the results. This example filters for a single take.

```powershell
$tool = "tools/blender/skyrim_scene.py"
$rows = @(python $tool list $zip --filter "/BillyySkiss1-2" | Out-String | ConvertFrom-Json)
$rows | Format-List
if ($rows.Count -ne 1) { throw "Choose one exact take" }
python $tool import $zip --member $rows[0].member --speed $rows[0].speed --male $male --female $female --decoder $decoder --out .cache/pair-preview --bake-affine
```

Strict reference decoding is the default. The example needs `--bake-affine`
for positive nonuniform joint scale. This preserves joint centers within the
reference converter's tolerances. It cannot reproduce scaled mesh surfaces.
Use `--blender-suffixes` only for a rig requiring that naming convention.
Choose the rating yourself. By default both pack and scene declare `sfw`.
Pass `--adult` for mature content to set both ratings to `mature` and add the
scene tag `adult`. Source tags never set ratings or request outfit changes.

Only `--adult --temporary-coats` also adds the scene tag `temporary_coats`
and generates a separate scene ID. The private report records that choice.
This allows a separate F4 opt-in on each play for both actors' coats only.
Clothing stays on unless exact outfit recovery is confirmed for both actors.
Retail support is wired-but-unverified. Ambiguous garment states keep both actors dressed.

The output directory must be new. Keep `report.json` private. Only `pack/`
contains the manifest and two clips. Run `backlot-cli lint` and
`backlot-cli audit` on its manifest before testing. For a local Story Mode
preview, place that pack under a unique folder in `Backlot/packs/` with
a build supporting `shared_origin` and its reserved `shared_origin_full_body`
mask. Clip filenames combine the generated scene ID and role. Choose F4 Preview and bind actor 0 to
initiator and actor 1 to target. The scene plays once at unit rate. It has
no automatic trigger. Keep all derived clips local unless licensed to share.

## Scope and checks

- Listing checks metadata and filenames. Import additionally validates both
  tracks and requires identical clocks, unit scales and world-space bind pelvis
  XY coordinates. Each rig's bind pelvis defines the origin for its reference
  and playback clips, so different origins would shift the actors relative to
  each other. After clip quantization the first pelvis positions must be
  0.05 to 2 m apart horizontally (inclusive) and both pelvis forward vectors
  must have horizontal length at least 0.0001 for a usable heading. Spine
  and neck aiming reject near-opposite directions with ambiguous twist.
  OStim navigation,
  actions, expressions and script behavior are never replayed. Timing comes
  from the HKX tracks. The node uses the standing support profile.
- Each take plays once without looping, even when its source repeats. The
  private report records each role's peak decoded pelvis displacement
  (`max_pelvis_delta_m`) and minimum skeleton scale (`min_live_scale`).
  Displacement uses the starting horizontal position and rest-relative height.
  Native playback limits displacement to 0.65 m times the live skeleton scale.
  Export rejects takes above 0.65 m for either role. The picker warns above
  0.52 m because actors at scale 0.8 can lose motion. Check both actors
  against the report before previewing on smaller rigs.
- The reader accepts ordinary single-disk ZIPs without comments, up to 512 MiB
  and 50,000 entries. It reads only bounded metadata and the two selected
  motions. Supported namespaces are BillyysHuman, BillyysLesbian, BillyysFemDom
  and K4. A namespace can have zero eligible takes. Explicit placement,
  furniture, known prop tags, additional actors and non-unit actor scale
  are unsupported. Metadata cannot establish that a take has no implicit
  dependencies. Review source requirements before importing.
- **offline-only**. The local BillyySkiss1-2 example decoded at 30 fps for
  8 seconds and passed manifest lint. Body-matrix audit reported overlap,
  ground penetration, knee range, skating and angular speed failures.
  Successful conversion alone does not establish physical fit or in-game
  playback. Run `python tools/blender/test_skyrim_scene.py` for synthetic tests.
