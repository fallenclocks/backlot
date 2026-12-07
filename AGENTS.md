# Backlot — North Star, Architecture & Engineering Rules

> **Living North Star:** Keep this file, [`CLAUDE.md`](CLAUDE.md), [`docs/src/content/docs/contributing/architecture.md`](docs/src/content/docs/contributing/architecture.md), and [`docs/src/content/docs/contributing/roadmap.md`](docs/src/content/docs/contributing/roadmap.md) synchronized as milestones ship. Use [`docs-internal/NORTHSTAR_AUDIT_PROMPT.md`](docs-internal/NORTHSTAR_AUDIT_PROMPT.md) for independent gap audits against our North Star.

---

## 1. North Star & Product Mission
- **What Backlot Is:** Open-source (`MIT OR Apache-2.0`), **strictly single-player** (fail-closed Online/anti-cheat gate; zero Rockstar assets/keys shipped), self-reliant **Universal Game Bridge & Animation/World Modding Platform** for Windows `x86_64` **RAGE 8 (`RDR2.exe` Story Mode testbed)** targeting **RAGE 9 (`GTA VI`)**.
- **Why Backlot Exists (Eliminating the 4 Legacy GTA V / RDR2 Modding Walls):**
  1. **Virtual Asset Mounting & Load-Time Delta Patching (`backlot-vfs`):** Replace destructive `.rpf` edits and last-file-wins `dlclist.xml` / `.ymt` / `.meta` surgery with zero-alloc `BacklotFiDevice`, lazy open-time tree-preserving XML delta patching, and automatic pool scaling (`PoolAdjustmentPlan`).
  2. **Open-Source Self-Healing Single-Fiber Bridge (`backlot-scan` + `backlot-native`):** Eliminate ScriptHook Title-Update cliffs and fiber wars (`SHV` vs `RPH` vs `SHVDN`) via `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), `dump-anchors`, `auto-sig`, SEH/VEH fail-closed guards, and `Backlot.asi` owning the single script fiber.
  3. **1-Click Modpacks & Split Storage:** Canonical split paths (`<GAME_ROOT>/Backlot/{packs,plugins}` for portable packs/mods; `%LOCALAPPDATA%\Backlot\{user,saves,logs}` for persistent saves/logs/settings with zero OneDrive locks), USVFS/MO2/Vortex clean load ordering, conflict linting, and VEH crash-blame attribution.
  4. **Native-Grade Creative & World Primitives:** Compact `.bclip` + Multi-Chain 6-DoF IK + `.bsdf` corridors, live F4/F9 creator tools, persistent `QuestGraph` & `WorldChronicle`, 3D `.ogg`/`.wav` spatial audio & lip-sync, and composable world/Euphoria primitives (`host.*` Lua 5.4 + C-ABI v0.12).

## 2. Project Context & Engineering Scope
- **Backlot** (`c:\dev\backlot`) is a local, consensual **adult** 3D animation, soft-tissue biomechanics, corridor SDF, and custom-body modding engine (`z_up_rh` coordinates: `-Y` forward, `+Z` up, `+X` character left, meters).
- Treat all adult anatomical systems (`oral`, `vaginal`, and `anal` corridors, custom body `.bmesh` v1 assets, `.bsdf` signed distance grids, 15 semantic corrective morphs `MORPH_CHANNELS`, soft-tissue viscoelastic profiles, and GPU `DeformField` deformation) neutrally and rigorously as 3D geometry, character rigging, biomechanical contact physics, and graphics engineering on strictly adult human anatomy.

## 3. 4-Layer Architecture & Workspace Crate Map
Keep the workspace DAG strictly acyclic across all 15 Rust crates. The layers below group crates by **responsibility**; they are **not** the dependency order (that is the tier list under the table).

| Layer | Crates | Responsibility |
| :---: | :--- | :--- |
| **Layer 0 — Discovery & Native Hooks** | `backlot-loader`, `backlot-scan`, `backlot-native` | Proxy DLL bootstrap, PE/RTTI/SIMD/xref scanner, x64 detours, `scrNativeCallContext`, `crSkeleton` / `crFrame` hooks, `dx12_overlay` / `vulkan_overlay` |
| **Layer 1 — Bridge, VFS, Audio & Runtime** | `backlot-bridge`, `backlot-vfs`, `backlot-audio`, `backlot-runtime` | Engine-agnostic `WorldSnapshot` & typed domain commands, `BacklotFiDevice` lazy XML VFS, 3D audio/lipsync, `RuntimeHost` tick loop, cosave & IPC server |
| **Layer 2 — Plugin ABI & Sandbox SDK** | `backlot-plugin-abi`, `backlot-sdk` | Zero-dependency `#[repr(C)]` **C-ABI v0.12** (`ABI_MAJOR = 0`, `ABI_MINOR = 12`), sandboxed Lua 5.4 `host.*` (zero-I/O by default, strict `docs_parity`) |
| **Layer 3 — Frameworks & UI** | `backlot-stage`, `backlot-cast`, `backlot-menu`, `backlot-menu-asi` | Animation/scene runner, IK, soft-tissue/corridor physics, body meshes; Living World sim & quests; standalone `serde`-only `backlot-menu` + `BacklotMenu.asi` |
| **Entrypoints & Tooling** | `backlot-asi`, `backlot-cli` | Live `Backlot.asi` Win32 entrypoint (`win32_entry.rs`) + `backlot-cli` (`audit`, `calibrate-mesh`, `import-motion`, `physics-test`, `conformance`, `package`, `studio`, `live smoke`, `live screenshot`, `live cycle`) |

- **Real dependency tiers** (`TIERS` in [`crates/backlot-cli/tests/workspace_layers.rs`](crates/backlot-cli/tests/workspace_layers.rs); a crate may depend only on strictly lower tiers, dev-dependencies included): **T0** `backlot-plugin-abi`, `backlot-menu`, `backlot-bridge`, `backlot-scan`, `backlot-loader` · **T1** `backlot-vfs`, `backlot-audio`, `backlot-sdk`, `backlot-menu-asi` · **T2** `backlot-native`, `backlot-stage` · **T3** `backlot-cast` · **T4** `backlot-runtime` · **T5** `backlot-asi`, `backlot-cli`.
- `backlot-native` and `backlot-stage` are T2 siblings and must **never** depend on each other. If the graph legitimately changes, update `TIERS` in the same change.

## 4. Non-Negotiable Engineering Guardrails
1. **Native-First Rendering (`VS2`/`VS3`):** Post-Present DX12 3D custom-mesh rendering is **demoted strictly to `DebugCutawayOnly`** QA visualization. Shipping character soft-tissue deformation, skin micro-material response (`T2A`), and wardrobe layering run natively inside RAGE's G-buffer (`backlot_tier2_deform.hlsl` / `CSMainVelocity`) and `fiDevice` VFS (`BacklotFiDevice` / MetaPed).
2. **100% Native Vanilla Body Compatibility (`T1A`–`T2B`):** Interaction-mesh retargeting, Havok affordance scans, contact-preserving transitions, procedural life, strain micro-materials, direct touch admittance, and XPBD tethers must work seamlessly on **100% native vanilla characters** as well as custom `.bmesh` bodies.
3. **Platform Primitives, Not Hardcoded Behaviors (`VS4`):** Expose low-level RAGE physics (`CFragInstNM`), `CWanted`, `CEvent`/`CShockingEvents`, weather/lighting/interior telemetry, and scene handoff hooks cleanly via C-ABI + Lua; never hardcode gameplay mod behaviors into the core engine.
4. **Observe & Layer, Never Hijack:** Never overwrite Rockstar's native daily NPC schedules; acquire temporary leases via `EntityLeaseRegistry` during active scenes and release cleanly on abort/teardown.
5. **Real-Time Script-Fiber Safety & Clean Boundaries:**
   - Zero heap allocations or blocking mutexes/I/O on hot script-fiber paths; wrap native calls and raw game pointer reads in SEH/VEH guards (`try_read_mem`).
   - Fail closed unless single-player is proved: the gate is `Unknown` → `Confirmed` (after `30` consecutive clean probes) → latched `Tripped`, and "cannot tell" is unsafe. `single_player_safe` is `true` only while `Confirmed`; nothing but the script-fiber foothold may be installed before that, and a trip issues no native calls at all.
   - Preserve crate isolation: `backlot-menu` depends only on `serde`; `backlot-plugin-abi` has zero external runtime dependencies.
   - Maintain 1:1 `docs_parity` between [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/src/content/docs/plugins/lua-api-reference.md`](docs/src/content/docs/plugins/lua-api-reference.md), and [`docs/llms-full.txt`](docs/llms-full.txt).

## 5. North Star Execution Status (Synced to `main`)

Use exactly three status labels, defined in [`docs/src/content/docs/contributing/roadmap.md` — Status Labels](docs/src/content/docs/contributing/roadmap.md#status-labels): **offline-only** (tested against mocks; nothing reaches the game, or the live backend forwards to a stub), **wired-but-unverified** (a code path into the game exists; no recorded per-feature in-game run) and **live-verified** (dated in-game evidence committed to the repository). **No feature is labelled live-verified today**, though an unattended `live cycle` harness pass on retail `RDR2.exe` Story Mode is archived at [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md). Label from the code, never from a doc sentence or a commit subject; when unsure, pick the weaker label. Confirmed gaps are listed in [`docs/src/content/docs/contributing/roadmap.md` — Known Gaps](docs/src/content/docs/contributing/roadmap.md#known-gaps).

| Track | GitHub Issues | State on `main` | Remaining Gate |
| :--- | :--- | :--- | :--- |
| **Vertical Slices (`VS1`–`VS4`)** | `#19`, `#20`, `#21`, `#22` | `VS1` wired-but-unverified (pose path; mesh response offline-only). `VS2` offline-only (no G-buffer hook). `VS3` offline-only (no `fiDevice` hook; three garment actions wired-but-unverified). `VS4` offline-only (most ops end in the stub; wanted level wired-but-unverified). (`2bceff7`, `45a6a60`, `c1d5439`, `381659f`) | Live hooks for `VS2`–`VS4`, then retail `RDR2.exe` visual QA |
| **Next-Gen Tiers (`T1A`–`T2B`, `T3`)** | `#23`, `#24`, `#25`, `#26`, `#27` | `T1A`, `T1B` wired-but-unverified. `T2A` offline-only (depends on `VS2`). `T2B` pose path wired-but-unverified (C-ABI since v0.10); Euphoria, cloth and rope offline-only. `T3` Pose Composer wired-but-unverified; `import-motion` and packaging are offline tools. (`85ccae9`–`dd5c657`) | Live retail `RDR2.exe` Story Mode validation |
| **M0–M3 Tooling & DX** | `#6`, `#7`, `#8`, `#11` | All wired-but-unverified except `#8`: `#11` `live smoke`/`live screenshot` (`0bdddc9`) and `live cycle` (10/10 harness pass archived in `docs-internal/evidence/2026-12-06-rdr2-live-cycle/`), `#7` prompts/L2/pagination (`10e0eb9`), `#6` F4/F9 Inspector & Log Console (cash and Honor read zero live). `#8` reputation offline-only: the live snapshot never fills it and `adjust_world_reputation` is a no-op live (`10e0eb9`, `4adc5b1`) | Live `RDR2.exe` QA + remaining `#8` Sprint A–D native/cosave/legacy-mod items (`frontier-encounters`, Honor pop-up, exact outfit restore) |
| **Hot Reload & RAGE Hooks** | `#2`, `#4`, `#5`, `#12`, `#13`–`#16` | `#17` & `#18` waves implemented offline, pose path wired-but-unverified (`e8a0114`–`ced86cb`); `#12` `BacklotCore.dll` loader split unimplemented | Offline `#12` core split + live `RDR2.exe` Story Mode hooks & verification |

## 6. Workspace Build, Verification & Git Workflow
- **Shell Syntax:** Use Windows **PowerShell 5.1** chaining (`; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }`, never `&&`).
- **Required Offline Checks Before Pushing Rust/Blender/Lua Changes:**
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --profile dev-fast -p backlot-bridge -p backlot-menu -p backlot-native -p backlot-sdk -p backlot-runtime -p backlot-cli` (or `--workspace`)
  - `python tools/blender/test_backlot_body_kit.py` (when touching body kit / `.bmesh` / Blender scripts)
- **Live Verification Command:** `backlot-cli live smoke` against an attached retail `RDR2.exe` Story Mode session. `backlot-cli live cycle` is the unattended wrapper (build → deploy → launch → wait for `single_player_safe` → `live smoke` + `live screenshot` → quit → JSON report); its 2026-12-06 harness pass is archived under [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md). See [`docs/src/content/docs/contributing/discovery-playbook.md`](docs/src/content/docs/contributing/discovery-playbook.md).
- **Git & Issue Discipline:** Never stage `.cache/` artifacts; keep any issue requiring live `RDR2.exe` verification **open** with `[-]` progress comments and exact verified counts until live-tested in-game. A feature becomes **live-verified** only when the dated evidence (report, log or screenshot) is committed and cited.

## 7. Custom Studio Body Pipeline (`tools/blender/build_studio_custom_bodies.py`)
- **Base Assets:** Build studio characters from **Blender Studio's CC0 Human Base Meshes Bundle (`v1.4.1`)** (cached locally under `.cache/assets/human-base-meshes/`; `Body Female - Realistic` / `Body Male - Realistic` baked at `Multires` Level 1, ~43k quads + eyeballs) rather than coarse procedural cylinder lofts.
  - Keep `tools/blender/backlot_body_kit.py`'s pure-Python generator and `python tools/blender/test_backlot_body_kit.py` green for CI/offline pack generation.
- **Arm Repose (A-pose -> Canonical `rage9_biped_v1` T-pose):**
  - Split edges below the axillary crease (`z_cut`) into **3 disconnected topological islands** (`torso_island = 0.0`, `arm_l_island = 1.0`, `arm_r_island = 1.0`), then solve **Discrete Harmonic Diffusion** strictly over the tight upper-shoulder collar with **Dual-Quaternion skinning** (`use_deform_preserve_volume = True`) + localized deltoid/axilla smoothing.
  - Never rely on naive `abs(x)` thresholds (which bleed into lateral ribs/lats or stretch wide-stance feet) or `ARMATURE_AUTO` (which fails Bone Heat on tight finger webbing / closed mouth bags).
- **Anatomical Cavities & Contract Parity (`docs/src/content/docs/animators/custom-body-and-morph-contract.md`, `crates/backlot-stage/src/body_mesh.rs`):**
  - All three orifices (`oral`, `vaginal`, `anal`) must be **naturally closed / tucked at rest (`morph = 0.0`)** and open smoothly when driven by the 15 canonical `MORPH_CHANNELS` Shape Keys.
  - Maintain strict manifold & septum guarantees: `open_edges == 0`, `nonman_edges == 0`, `unweighted_vertices == 0`, and parallel-ascending non-intersecting vaginal/anal canals with `>= 20 mm` rest and `>= 10 mm` simultaneous max-dilated rectovaginal septum clearance. These minimums are `SEPTUM_MIN_REST_MM` / `SEPTUM_MIN_DILATED_MM` in [`tools/blender/backlot_body_kit.py`](tools/blender/backlot_body_kit.py) (the single source; change them only there). They are authored constants with no recorded derivation. A body whose septum cannot be measured fails the build.
  - Carve pelvic/anal canals using single-quad `bevel(..., segments=1)` -> edge-subdivided 12-vertex ordered perimeter loop -> indexed `extrude_edge_only` progression -> terminal vertex cap fan (no internal center grids or `atan2` re-ordering).

## 8. Verified Blender Pitfalls to Avoid
- **Assign Material Slots First:** Populate all material slots on the mesh **before** assigning `face.material_index` in `bmesh` (`mesh.materials.clear()` resets every face's `material_index` back to `0`).
- **Initialize Every Shape Key Value to `0.0`:** In Blender `shape_key_add(name, from_mix=False)`, explicitly set `kb.value = 0.0` and keep `mesh_obj.active_shape_key_index = 0` so resting meshes never save or render pre-morphed.
- **Isolate Mouth Bag via Ray-Cast Occlusion:** Use `BVHTree.FromBMesh` `-Y` forward occlusion to detect hidden internal mouth-bag vertices (never unconstrained BFS, which escapes through mouth corners onto cheeks/chin). Keep `Basis` exterior facial geometry untouched at rest, rotate jaw smoothly around TMJ via corner-routed Dijkstra masks without vertical offset past outer chin skin, and keep mucosa matte-moist (`Roughness ~0.55`, `Specular ~0.22`) with calibrated linear-RGB skin tones (`~0.42-0.48` red).
- **Visual QA in Blender:** Always verify builds using multi-angle rest + morphed offscreen OpenGL renders (`bpy.ops.render.opengl(write_still=True)`) and inspect the PNGs directly, rather than trusting `get_screenshot_of_area_as_image` (which can capture an unredrawn OS window buffer). Preserve existing user scenes when creating/refreshing `BacklotCustomBodyQA` and save `.blend` updates with `copy=True`.
