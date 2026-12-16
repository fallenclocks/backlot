# Left sleeve control for #82

Run from the repository root with Python 3.11+ and a fresh output directory.

```powershell
python tools/dev/sleeve_control.py .cache/sleeve-control
python tools/dev/test_sleeve_control.py
```

The original shoulder-to-wrist garment has a raised dorsal tab on the left
cuff. Its only material uses an opaque red/cyan BC1 checker. The versioned
`control.json` identifies the mesh and diffuse map by filename and SHA-256.
Keep the generated files local. This is offline builder input only. The
numeric bend test exercises the exported palette and weights.

## Drawable conversion (offline-only)

The standalone and paired builders previously generated a straight cylinder
with a 53 mm radius at every detail level. Both now use the original generated
`.bmesh` geometry. The converter rotates the mesh into the diagonal forearm
frame and anchors the wrist at the previous distal center without scaling.
The full garment spans 0.50 m along that axis, from −0.382 m to +0.118 m
relative to the old segment start at (0.366, −0.005, 0.188) m. The 50/50
elbow blend lies at −0.122 m. Check that position during placement review.
The converter reuses body skin weights and UV tangents with an explicit
sleeve map. The palette changed from `0xC452/0x2B6E` to `37873/53675`
(left upper arm and forearm). Both builders require both tags in every LOD.
Private template palette membership is unverified and the private run is pending.
All three levels use the same 119 vertices and 576 indices. A template with
insufficient capacity fails the build.

The builders regenerate the mesh in memory without checking the manifest
hash. Checker mode generates its own texture independently of `checker.dds`.

The synthetic regression checks the packed float32 positions, index order
and bounds. The radius increases from 53 mm to 78 mm at the cuff. On both
cuff rings the dorsal tip reaches 114 mm while the opposite side stays at
78 mm. The absolute radius tolerance is 0.001 mm (1e-6 m).

Private template capacity, native placement, actor isolation and retail
rendering still require separate proof.
