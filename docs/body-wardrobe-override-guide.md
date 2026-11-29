# Body & Wardrobe Override Pack Guide (Zero-Code)

Author custom body proportions, typed sockets, `.bsdf` local signed-distance grids, reactive bone drivers, spring bones, and semantic garment state transitions in a **data-only `manifest.toml` pack** — zero Lua or C++ required.

Because Backlot resolves `[sockets.<name>]`, `[[contact_drivers]]`, `[[spring_bones]]`, and `[garment_states.<id>]` across loaded packs in dependency order (`E0203` explicitly permits socket-, driver-, spring-bone-, and garment-only packs), every animation pack and gameplay plugin adapts automatically to custom body meshes and outfits.

---

## 1. Copy-Pasteable Zero-Code Override Pack (`manifest.toml`)

```toml
schema_version = 1

[pack]
id = "acme.body-wardrobe-override"
name = "Acme Body & Wardrobe Override"
version = "1.0.0"

# 1. Typed Sockets + Optional Pre-Baked Local SDF (.bsdf)
[sockets.oral_cavity]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.095, -0.038]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.028
min_depth_m = 0.0
max_depth_m = 0.14
curve_bend_deg = [12.0, 0.0]
sdf_path = "sdfs/head_proxy.bsdf"

[sockets.pelvic_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.08, -0.04]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["GEN_Base", "GEN_Mid", "GEN_Tip"]
segment_radii_m = [0.020, 0.019, 0.016]
max_bend_per_joint_deg = 22.0

[sockets.upper_chest_soft]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.13, 0.0]
proxy_part = "chest"
kind = "surface_patch"
patch_radii_m = [0.11, 0.06, 0.09]
compliance = 0.75
max_squish_mm = 28.0

# 2. Contact-Driven Facial / Soft-Tissue Deformations
[[contact_drivers]]
id = "oral_jaw_and_cheek"
source_socket = "oral_cavity"
inputs = ["depth_m", "radial_strain", "radial_offset_x"]
targets = [
  { bone = "FACIAL_jaw", channel = "rot_x_deg", curve = [[-0.02, 0.0], [0.01, 24.0], [0.10, 32.0]], scale_by = "radial_strain" },
  { bone = "FACIAL_L_Cheek", channel = "pos_x_mm", source = "radial_offset_x_pos", gain = 0.85, clamp = [0.0, 14.0] },
]

# 3. Second-Order Spring Bones (Secondary Motion / Soft Tissue)
[[spring_bones]]
id = "chest_secondary"
bone = "SKEL_Spine3"
freq_hz = 4.2
damping = 0.55
max_offset_mm = 18.0
max_rot_deg = 12.0

# 4. Semantic Garment State Table (Worn -> Open -> Displaced -> Removed)
[garment_states.heavy_coat]
slot = "outerwear"
worn_drawable_id = 12
worn_thickness_mm = 14.0
open = { drawable_id = 13, texture_id = 0, thickness_mm = 10.0, exposes_flags = [] }
displaced = { drawable_id = 14, texture_id = 0, thickness_mm = 6.0, exposes_flags = ["EXPOSED_TORSO"] }
removed = { drawable_id = 0, texture_id = 0, thickness_mm = 0.0, exposes_flags = ["EXPOSED_TORSO"] }
```

---

## 2. Baking `.bsdf` Local SDFs from Blender

For complex face/jaw, torso, or prop surfaces where coarse ellipsoids/capsules are not accurate enough:

1. In Blender (`tools/blender/backlot_export.py` enabled), select your mesh and a `SOCKET_*` Empty.
2. Open **3D Viewport -> Sidebar (`N`) -> Backlot -> Bake Local SDF**.
3. Blender samples a bone-local 3D signed-distance grid (default `16 × 16 × 16` quantized `i8` at `1.0 mm` precision = **4,136 bytes** including 32-byte header and 8-byte FNV-1a-64 checksum) into `sdfs/<socket_name>.bsdf` and populates `sdf_path` on the socket.

---

## 3. Validate & Hot-Reload

```bash
# Validate manifest syntax, socket bounds, garment flags, and relative .bsdf paths
cargo run -p backlot-cli -- lint packs/<your.pack>/manifest.toml --format json
```

During live testing, click **Hot-Reload Packs** in Backlot Live Studio (or send `HotReloadPacks` over Studio IPC) to reload your pack in-place.
