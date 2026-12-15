# Local body sets v1

**offline-only**. [Check and save in the Windows picker](skyrim-parts-picker.md).
The preview labels each map with its source slot, format and dimensions or
neutral status. Save replays the selection, verifies staged bytes and publishes
one new directory by exclusive rename. Keep the whole directory private.
Existing standalone mesh readers can still open each unchanged v1 mesh.

## Native drawable builder input

Use SHA-256 of the exact `body-set.json` bytes as the local identity.
The canonical encoding is Python json.dumps with sorted keys, two-space
indentation, ASCII escaping and a final LF. Hashes are lowercase hex. Ignore
optional local settings. Validate every file before applying any part.
Recheck the pinned identity and fail closed on missing, changed or unsupported
data. The manifest contains no absolute paths.

- schema_version 1, sex female/male, weight 0/1 or null for unnamed endpoint,
  positive meters_per_unit, skeleton_sha256 and mode textured/neutral.
- parts.body, parts.hands and parts.feet each name a sibling ROLE.bmesh by file
  and sha256, with NIF source_sha256 and shape. Use that mesh's ordered bone IDs,
  column-major inverse binds and normalized four weights. bind_sha256 covers the
  decoded bone ID/matrix pairs in default Python JSON encoding. All material_ids
  listed for this part share the selected shape's shader. Keep vertex splits.
- shader_slots preserves nine relative SSE references or an empty list for no
  property. Never open those paths at runtime. textures contains diffuse (0),
  normal (1), subsurface (2) and specular (7). Each has source and status.
  Resolved entries add file ROLE-SEMANTIC.dds, sha256, width, height, levels and
  format. A neutral entry with null source means absent. A present source left
  neutral means the user chose neutral mode. Textured mode requires diffuse and
  every referenced supported slot in every part.
- Import matches complete relative paths case-insensitively below a user-selected
  root, including an optional archive prefix. Choose a single variant with its
  textures directory. Loose skin folders and ZIP, RAR or 7z are supported.
  DDS is bounded to 96 MiB, 8192 per dimension, single 2D BC1–5 or BC7 UNORM
  with exact mip payload size. Validation checks structure and hashes, not
  individual compressed texels. Labels cannot detect a mislabeled source image.

## Rendering and losses

UV origin is top-left, U right, V down, unchanged from SSE. Sample diffuse RGB
as sRGB and alpha and data maps as linear. Preserve DDS bytes. No fitted
specular-to-roughness curve or channel repacking is applied. Treat specular
as a linear mask. Other shader slots are references only. Use normal_space
from the shader flag. Model normals need the source-to-target basis
(-X,-Y,+Z). For tangent normals rebuild the frame per face from position
and UV derivatives. With a geometric normal, tangent_faces counts UV
determinant signs for B = sign × cross(N,T). Separate mirrored islands.
Use the geometric normal on degenerate UVs. Native channel orientation and
lighting still need display checks.

The picker reports discarded faces and projected helper weights. Independent
helper motion and original bind rotations are lost. The neck test looks for
a closed midline-crossing upper torso boundary. The ±15° probe rotates hand
or foot influences around exported pivots with the proximal joint held still.
These are diagnostics. They cannot certify head fit, clothing, all animation
poses or retail display.

## Offline readback, 2026-12-14

Three private imports replayed identically. All nine meshes and 33 referenced
part maps passed readback. Counts include shared maps once per part. All three
body-side neck candidates formed closed loops. Gaps are maxima over both sides
of the wrists and ankles, in millimetres.

| Source | Resolved maps | Neck points | Rest | ±15° |
| --- | ---: | ---: | ---: | ---: |
| UBE Release | 9 | 80 | 0.001556 | 0.001556 |
| HIMBO 0 | 12 | 26 | 0.000143 | 0.0163 |
| HIMBO 1 | 12 | 26 | 0.09369 | 0.09369 |

UBE supplies diffuse, tangent normal and subsurface for each part. Specular is
absent. Both HIMBO endpoints used The New Gentleman skin maps for body and feet
plus separate hand maps. All three parts resolved diffuse, model normal,
subsurface and specular. These checks establish compatibility of the referenced
maps only. The New Gentleman archive lacks the hands for a standalone mesh set.
