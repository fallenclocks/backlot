# Check Skyrim SE wrist seams

**offline-only** · Use Python 3.11+ and NumPy 2.x with the loose NIF inputs
supported by the [body importer](skyrim-body.md). Supply one matching body,
pair of hands and skeleton. Choose an unused report path under a private folder.

```powershell
python -B tools/blender/skyrim_wrist_seams.py .cache/body/body0.nif .cache/body/hands0.nif .cache/body/xp32.nif --body-shape 3BA --hand-shape Hands --out .cache/body/wrists/0-xp32.json
python -B tools/blender/test_skyrim_wrist_seams.py
```

Omit shape names for unambiguous files. Add `--drop-degenerate` only if
you accept the importer's removal of zero-area faces, as needed for UBE
Release Body. Both parts use the body's scale, the same rig and explicit
helper collapse. The JSON includes input and output SHA-256 hashes and both
fit reports. A standalone hand conversion may derive a slightly different
scale from the skeleton pelvis and therefore produce different bytes.

## Correspondence

The diagnostic finds open edges using the triangles retained in each decoded
export and the original source world rest positions. It groups exact position
duplicates for edge incidence. Opposing split edges sharing a tip may also
share a vertex within 0.001 mm when skin weights and slots match. A doubled
interior strip closing at both ends with matching UVs and skin data allows
0.015 mm. These incidence checks leave source positions unchanged. See
[male parts](skyrim-male.md) for measured examples and the supported 36-byte
color layout. The [set picker](skyrim-parts-picker.md) runs the rest check on
both wrists and ankles.

The body needs a weighted pelvis on its retained
surface. Separate parts must have no direct pelvis influence. Each hand needs
weighted hand, index and little finger base joints, and each foot needs a
weighted foot joint after helper collapse. This rejects accidental reuse of
the same hands as both inputs. Each side needs one closed boundary
with some forearm influence. Every ring weight must map to the same side's
forearm or hand. A missing, branched or ambiguous ring stops the command.
The limit is 1,024 distinct positions and 65,535 original-index pairs per side.

Each group must have exactly one counterpart within 0.25 mm in both
directions, with matching adjacency around the ring. Any copy within range
of a competing group makes the match ambiguous. Every pair of copies in the
matched groups must also meet the distance limit. This diagnostic radius
allows for the source offsets observed on compatible meshes (up to 0.157 mm).
Crossed CBBE weight endpoints differed by over 4 mm at some wrist vertices.
No existing QA gate is changed. Geometric compatibility alone cannot prove
file provenance or that other body regions match.

The pure function `skyrim_wrist_seams.match_boundaries(body_bytes, part_bytes,
meters_per_unit, body_shape=None, part_shape=None)` returns lists of original
index pairs keyed by `L` and `R`, or raises `ValueError`. The function defaults
to all original faces. When faces may be dropped, pass the decoded index
buffers as `body_faces=body_mesh["indices"]` and `part_faces=part_mesh["indices"]`.
Both flat indices and N×3 triangle arrays work. Pass
`joints=("Calf", "Foot")` for ankle correspondence. The replay covers wrists
only. If both meshes split a position into two copies, all four combinations
are tracked through fitting and motion. No frame chooses new neighbors.

## Read the replay

The script decodes both exported meshes and applies linear blend skinning
with a fixed forearm. It rotates the hand around its fitted pivot by ±15°,
±30° and ±45° on each of two axes. Twist follows the forearm to the wrist.
Bend follows the index-to-little knuckle line projected perpendicular to
twist. Each side records fitted rest and twelve independent poses in
`frames`. Inspect `max_displacement_mm` to distinguish a stationary seam
from a moving seam whose gap stayed constant.

Each row in `sides.L.pairs` or `sides.R.pairs` contains original zero-based
vertex IDs, source and fitted gaps, and the largest Euclidean gap in mm over
all 13 frames with its motion and angle. The first peak wins ties. The
following flags compare the same pair throughout, using a 0.001 mm allowance
for floating-point noise at meter scale.

- `fit_opened` compares fitted rest to source rest.
- `motion_opened` compares the peak to fitted rest.
- `opened_from_source` compares the peak to source rest.

A completed run can report openings. Inspect the counts and absolute gaps
even if the command succeeds. This measures sampled separations only. It
does not close seams, detect intersections, evaluate morphs or establish
in-game appearance.

## Offline sample

Worst gap across both sides in mm, rounded to six decimals. Each cell used
the matching body and hands with the named female skeleton.

| Input | XP32 | ygNord | BodySlide SSE |
| --- | ---: | ---: | ---: |
| CBBE 3BA endpoint 0 | 0.156199 | 0.156199 | 0.156332 |
| CBBE 3BA endpoint 1 | 0.155388 | 0.155388 | 0.155528 |
| UBE Release | 0.001556 | 0.001556 | 0.001556 |

Across 534 original-index pairs, none grew beyond the numerical allowance
during fitting or replay. UBE's ring carried only forearm weights and stayed
stationary. The matching function accepted all three corresponding wrist
and ankle sets and rejected every crossed variant (six wrist and six ankle
cases). Generated fixtures separately exercise openings caused by fitting,
bend and twist, including a displaced duplicate.
