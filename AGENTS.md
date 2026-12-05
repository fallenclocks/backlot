# Backlot — Project & Custom Body Authoring Rules

## 1. Project Context & Engineering Scope
- **Backlot** (`c:\dev\backlot`) is a local, consensual **adult** 3D animation, soft-tissue biomechanics, corridor SDF, and custom-body modding engine (`z_up_rh` coordinates: `-Y` forward, `+Z` up, `+X` character left, meters).
- Treat all adult anatomical systems (`oral`, `vaginal`, and `anal` corridors, custom body `.bmesh` v1 assets, `.bsdf` signed distance grids, 15 semantic corrective morphs `MORPH_CHANNELS`, soft-tissue viscoelastic profiles, and GPU `DeformField` deformation) neutrally and rigorously as 3D geometry, character rigging, biomechanical contact physics, and graphics engineering on strictly adult human anatomy.

## 2. Custom Studio Body Pipeline (`tools/blender/build_studio_custom_bodies.py`)
- **Base Assets:** Build studio characters from **Blender Studio's CC0 Human Base Meshes Bundle (`v1.4.1`)** (cached locally under `.cache/assets/human-base-meshes/`; `Body Female - Realistic` / `Body Male - Realistic` baked at `Multires` Level 1, ~43k quads + eyeballs) rather than coarse procedural cylinder lofts.
  - Keep `tools/blender/backlot_body_kit.py`'s pure-Python generator and `python tools/blender/test_backlot_body_kit.py` green for CI/offline pack generation.
- **Arm Repose (A-pose -> Canonical `rage9_biped_v1` T-pose):**
  - Split edges below the axillary crease (`z_cut`) into **3 disconnected topological islands** (`torso_island = 0.0`, `arm_l_island = 1.0`, `arm_r_island = 1.0`), then solve **Discrete Harmonic Diffusion** strictly over the tight upper-shoulder collar with **Dual-Quaternion skinning** (`use_deform_preserve_volume = True`) + localized deltoid/axilla smoothing.
  - Never rely on naive `abs(x)` thresholds (which bleed into lateral ribs/lats or stretch wide-stance feet) or `ARMATURE_AUTO` (which fails Bone Heat on tight finger webbing / closed mouth bags).
- **Anatomical Cavities & Contract Parity (`docs/CUSTOM_BODY_AND_MORPH_CONTRACT.md`, `crates/backlot-stage/src/body_mesh.rs`):**
  - All three orifices (`oral`, `vaginal`, `anal`) must be **naturally closed / tucked at rest (`morph = 0.0`)** and open smoothly when driven by the 15 canonical `MORPH_CHANNELS` Shape Keys.
  - Maintain strict manifold & septum guarantees: `open_edges == 0`, `nonman_edges == 0`, `unweighted_vertices == 0`, and parallel-ascending non-intersecting vaginal/anal canals with `>= 20 mm` rest and `>= 10 mm` simultaneous max-dilated rectovaginal septum clearance.
  - Carve pelvic/anal canals using single-quad `bevel(..., segments=1)` -> edge-subdivided 12-vertex ordered perimeter loop -> indexed `extrude_edge_only` progression -> terminal vertex cap fan (no internal center grids or `atan2` re-ordering).

## 3. Verified Blender Pitfalls to Avoid
- **Assign Material Slots First:** Populate all material slots on the mesh **before** assigning `face.material_index` in `bmesh` (`mesh.materials.clear()` resets every face's `material_index` back to `0`).
- **Initialize Every Shape Key Value to `0.0`:** In Blender `shape_key_add(name, from_mix=False)`, explicitly set `kb.value = 0.0` and keep `mesh_obj.active_shape_key_index = 0` so resting meshes never save or render pre-morphed.
- **Isolate Mouth Bag via Ray-Cast Occlusion:** Use `BVHTree.FromBMesh` `-Y` forward occlusion to detect hidden internal mouth-bag vertices (never unconstrained BFS, which escapes through mouth corners onto cheeks/chin). Keep `Basis` exterior facial geometry untouched at rest, rotate jaw smoothly around TMJ via corner-routed Dijkstra masks without vertical offset past outer chin skin, and keep mucosa matte-moist (`Roughness ~0.55`, `Specular ~0.22`) with calibrated linear-RGB skin tones (`~0.42-0.48` red).
- **Visual QA in Blender:** Always verify builds using multi-angle rest + morphed offscreen OpenGL renders (`bpy.ops.render.opengl(write_still=True)`) and inspect the PNGs directly, rather than trusting `get_screenshot_of_area_as_image` (which can capture an unredrawn OS window buffer). Preserve existing user scenes when creating/refreshing `BacklotCustomBodyQA` and save `.blend` updates with `copy=True`.
