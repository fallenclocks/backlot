# Skyrim SE male parts (offline-only)

Extract the third-person NIFs privately. For HIMBO v5 Core 5.8, use
`meshes/actors/character/character assets` and choose the same weight endpoint
for all three parts. Use BodySlide's `CalienteTools/BodySlide/res/skeleton_male_sse.nif`.
Example from the repository root with local copies in a private folder:

```powershell
python -B tools/blender/skyrim_parts.py .cache/male/malebody_0.nif .cache/male/malehands_0.nif .cache/male/malefeet_0.nif --skeleton .cache/male/skeleton_male_sse.nif --collapse --out .cache/male/set-0
```

Choose a new output directory. Omit `--out` for a report. The body sets the
shared scale from a 0.95 m pelvis height. The three files remain separate.
`--collapse` explicitly merges known helper weights, including
`NPC GenitalsBase [GenBase]` and `NPC Genitals01 [Gen01]` into `SKEL_Pelvis`.
Review `collapsed_bones` on each part. Independent motion of these bones is lost.
No separate anatomical attachment, physics, textures or extra geometry is added.
The tested TNG attachment uses further joints without supported equivalents and
fails conversion even with collapse enabled.

## Measured source rest seams

Each passing set below had 13 wrist and 12 ankle vertex pairs per side,
including UV copies. Each output matched an independent conversion byte for
byte at the same scale. Numbers are maximum gaps across both sides in mm.

| Body and feet | Hands | Wrist | Ankle |
| --- | --- | ---: | ---: |
| HIMBO 0 | HIMBO 0 | 0.000132 | 0.000048 |
| HIMBO 1 | HIMBO 1 | 0.093700 | 0.016620 |
| TNG Main 1 and Core feet 1 | HIMBO 1 | 0.106926 | 0.001916 |
| TNG LP 1 and Core feet 1 | HIMBO 1 | 0.143779 | 0.168182 |

TNG 4.2.7 has no matching hands in the tested archive. The mixed rows used
explicitly selected HIMBO hands. TNG HP had 20 wrist points against 10 on
those hands at both endpoints. Main and LP at 0 also failed with HIMBO hands 0.
Swapping either HIMBO part across endpoints failed in both directions.
All tested TNG body variants and Core feet converted individually.
The 36-byte color layout derives geometric normals and discards vertex color.

Checks use original source coordinates. For edge incidence only, opposing
split edges with identical skin data may share a vertex within 0.001 mm.
An interior slit with matching UVs and the same two end points allows 0.015 mm.
Each original seam copy still has to match within 0.25 mm. No vertices move
during this check. This measures rest correspondence only. It does not prove
posed seam closure, rig compatibility in game or compatibility of other builds.
