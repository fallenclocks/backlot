# Backlot RAGE 8 / RAGE 9 Discovery & Interception Playbook

This playbook defines Backlot's **anchor-first reverse-engineering workflow** for finding, mapping, and hooking every major subsystem on **Red Dead Redemption 2 (`rdr2_testbed`, RAGE 8)** today and carrying those patterns cleanly to **Grand Theft Auto VI (`gta6`, RAGE 9)** on Day 1.

> **Related Docs:** [Roadmap & Stage Tracker](ROADMAP.md) · [Plugin & SDK Guide](plugin-sdk-guide.md) · [Crate Map](../crates/README.md)

---

## 1. End-to-End Discovery Pipeline (RDR2 Testbed → GTA VI Day 1)

```text
Live Process Dump (backlot-scan::dump_pe_module, up to 1 GiB)
   │
   ▼
backlot-cli dump-anchors <pe_dump> --base <0x...> --domains all --out anchors.json
   │  ├── .rdata strings + RIP-relative xrefs (LEA / MOV / CMP / CALL / JMP)
   │  ├── 1-hop CALL rel32 callees around every xref (iced-x86 aligned decode)
   │  └── MSVC x64 RTTI CompleteObjectLocator vtables (ASLR-relocated)
   │
   ├──▶ Ghidra / Binary Ninja / IDA MCP + Cross-Gen RDR2→GTA6 BinDiff
   │
   ▼
backlot-cli auto-sig <pe_dump> <rva_hex> --symbol <name> --out-blal <sig.blal>
   │  └── iced-x86 constant-offset wildcarding + executable uniqueness check
   │
   ▼
GameTargetProfile (AddressLib BLAL + NativeCrossmap BLCM + BoneIdMap)
```

### Offline CLI Commands

```sh
# 1. Sweep all 10 RAGE domains in a dumped PE32+ module
cargo run -p backlot-cli -- dump-anchors path/to/RDR2_dump.bin \
  --base 0x7ff712340000 --domains all --out /tmp/anchors.json --format json

# 2. Synthesize the shortest unique wildcarded AoB signature at a target RVA
cargo run -p backlot-cli -- auto-sig path/to/RDR2_dump.bin 0x123450 \
  --symbol rdr2_cr_skeleton_update --out-blal /tmp/rdr2_sigs.blal --format json

# 3. Inspect or validate AddressLib / NativeCrossmap binaries
cargo run -p backlot-cli -- addresslib /tmp/rdr2_sigs.blal --format json

# 4. Verify crSkeleton (Stage-2) and crFrame (Stage-1) hook symbols directly on an offline PE dump
cargo run -p backlot-cli -- disasm-pe path/to/RDR2_dump.bin --verify-cr-skeleton --verify-cr-frame
```

> **ASLR Rule:** Always pass `--base <runtime_image_base>` when running `dump-anchors` against a memory-mapped process dump, because MSVC `RTTICompleteObjectLocator` back-pointers and vtable method slots store relocated virtual addresses (`runtime_base + rva`), not the PE header's link-time `ImageBase`.

---

## 2. Domain-by-Domain Hook Map (`DiscoveryDomain::ALL`)

| Domain (`--domains`) | `.rdata` String & RTTI Anchors | Primary Hook / Table Target | Backlot Purpose & Invariant |
| :--- | :--- | :--- | :--- |
| **`script_vm`** | `"main"`, `"startup"`, `scrThread`, `GtaThread`, `scrProgram` | `scrThread::Run`, `scrNativeRegistrationTable` | Run `RuntimeHost` on the host script fiber (`ScriptFiberToken`), detect VM reset via `GetCurrentFiber()` change, dump `(hash, handler_rva)` native table. |
| **`ui`** | `"pause_menu"`, `"settings_menu"`, `"DATABINDING"`, `"UI_PROMPT"`, `"UIFEED"`, `"LITERAL_STRING"`, `CFrontendMenuManager`, `fwUi` | `DATABINDING` container/list mutators, `UIAPPS::LAUNCH_UIAPP`, `UIEVENTS`, `HUD::_UI_PROMPT_*` | Capture live Pause Menu `DATABINDING` paths/template aliases; inject native MCM rows (`NativeDatabindingMenuBackend`) and attach custom L2 NPC prompts (`SyncNativePrompt`). |
| **`animation`** | `"SKEL_ROOT"`, `"SKEL_Pelvis"`, `"FACIAL_"`, `"FB_Jaw"`, `crSkeleton`, `crSkeletonData`, `crmtNodeExpressions`, `fwAnimDirector`, `CFragInstNM` | Stage-1 `crmtNodeExpressions::Task` / `crmtNodeExpression::Task` / `crmtMotionTree::PoseTask` (`CrFrameLayoutSpec`) + Stage-2 `crSkeleton::Update` / `crFrame::FastPoseAndUpdate` | Write `.bclip` + Multi-Chain IK directly into verified **48-byte `RageTransformV` SQT** (`rotation`/`translation`/`scale` `[f32; 4]`) local pose buffers (never 64-byte `Mat34V`!); preserve `PH_*`/`CLOTH_*`/`HAIR_*`/`SH_*`/`GC_*`/`CP_*`; route `FACIAL_*`/`FB_*`/`MH_*`/`RB_*` to `PostFacialAndHelper`. |
| **`events`** | `"CEventShocking"`, `"CEventDamage"`, `"CEventGroupScript"`, `CPedIntelligence`, `CShockingEventsManager` | `CPedIntelligence::AddEvent`, `CShockingEventsManager::AddEvent`, `CEventGroupScriptAI` | Intercept, rewrite, or drop AI/damage/shocking events *before* AI reacts (`EventInterceptionPipeline`); drain script event queues into `WorldSnapshot`; inject custom events (`InjectGameEvent`). |
| **`entities`** | `"CPed"`, `"CVehicle"`, `"CObject"`, `"fwBasePool"` | Ped / Vehicle / Object `fwBasePool` + handle-to-address resolver | Zero-alloc `WorldSnapshot` capture (`SKEL_ROOT` ground Z, never raw waist Z without capsule offset), entity metadata, safe handle-generation checks. |
| **`camera`** | `"camGameplayDirector"`, `"camCinematicDirector"`, `camBaseCamera` | `camGameplayDirector` / scripted cam update | Spring-arm cinematic cameras, `FirstPersonStabilizer`, FOV/near-clip stabilization. |
| **`audio`** | `"audSpeechAudioEntity"`, `audEntity` | `audSpeechAudioEntity` / frontend sound trigger | Scene vocal/SFX cues and menu feedback sounds (`TriggerAudioCue`). |
| **`input`** | `"CControlMgr"`, `CControl`, `ioValue` | `WndProc` / `CControlMgr` + `PAD::DISABLE_ALL_CONTROL_ACTIONS` | `InputArbiter` focus stack + **200 ms post-close suppression grace window** so `Esc` never bleeds into the native pause menu. |
| **`physics_cloth`** | `"characterCloth"`, `"phBoundComposite"`, `phInst` | `characterCloth` capsule collider injector + `SET_ENTITY_NO_COLLISION_ENTITY` | Inject interactive body capsules (`InjectClothColliders`) and per-frame `thisFrameOnly = true` pairwise ped no-collision. |
| **`appearance_wanted`** | `"CPedProp"`, `"CWanted"`, `"CShopPedApparel"` | Ped wearables / component manager & `CWanted` BOLO tracker | `WearableFlags` inspection/swaps (`SetGarmentState`, `SetWearableProp`) and `PoliceBoloSnapshot` recognition matching. |

---

## 3. Live Runtime Sniffer & Struct-Diff Workflows (Studio IPC)

Once `Backlot.asi` is attached, **Backlot Live Studio** (`127.0.0.1:7879`, NDJSON IPC) supports live domain dumps and memory struct-diff probing:

1. **Trigger Live Domain Dumps (`TriggerDump`):**
   - `natives` → `logs/natives_dump.json`
   - `skeleton` → `logs/skeleton_dump.json` (run `BoneIdMap::from_rig_dump` against it on Day 1 to auto-map every non-root bone ID!)
   - `anim_dicts` → `logs/anim_dicts_dump.json`
   - `anchors` → `logs/anchors_dump.json`
   - `databinding` → `logs/databinding_dump.json` (open the Pause Menu → Settings in-game once, then dump to inspect every container path, row template alias, and UI event ID!)
   - `events` → `logs/events_dump.json` (logs live `CEvent` / `UIEVENTS` / `ScriptAiQueue` traffic + `EventInterceptionPipeline` allow/drop/rewrite actions)

2. **Live Before/After Struct-Diff Memory Probe (`StructProbeCapture` → `StructProbeDiff`):**
   - Use `StructProbeCapture { label: "before", base_addr, len }` via SEH-guarded `try_read_process_bytes` while wearing a hat/mask (or at full health / wanted level 0).
   - Change the single target state in-game (remove mask, take damage, raise wanted level).
   - Capture `"after"` and run `StructProbeDiff { before_label: "before", after_label: "after" }`.
   - `diff_struct_snapshots` reports exact byte offsets, 4-byte/8-byte integer & pointer diffs, and finite `f32` interpretations—eliminating guesswork when finding `CPed`, `CWanted`, or wearables offsets in a new RAGE build.

### Example NDJSON Requests (`127.0.0.1:7879`)

```json
{"op":"trigger_dump","kind":"databinding"}
{"op":"trigger_dump","kind":"events"}
{"op":"struct_probe_capture","label":"before","base_addr":140698834698240,"len":512}
{"op":"struct_probe_capture","label":"after","base_addr":140698834698240,"len":512}
{"op":"struct_probe_diff","before_label":"before","after_label":"after"}
```

---

## 4. RAGE 8 → RAGE 9 Invariant & Verified Layout Checklist

Keep every game-specific detail isolated behind `GameTargetProfile` and the `backlot-native` FFI boundary:
- **Coordinate basis:** Blender/Backlot is `z_up_rh` with `-Y` forward (`XYZ` Euler, `SKEL_ROOT` ground Z); RAGE is `z_up_rh` with `+Y` forward (`YXZ = 2` Euler, `GET_ENTITY_COORDS` capsule-center Z). Convert strictly via `backlot_native::basis`.
- **Verified 48-byte `RageTransformV` SQT Skeleton Stride (NOT 64-byte `Mat34V`!):** RAGE 8/9 `crSkeleton::m_LocalMatrices` stores **48-byte `RageTransformV` SQT** records (`rotation: [f32; 4]` at `+0x00`, `translation: [f32; 4]` at `+0x10`, `scale: [f32; 4]` at `+0x20`, 16-byte aligned; `m_ObjectMatrices` uses 64-byte `Mat34V` derived by `crSkeleton::Update`). Always write local pose overrides via `RageTransformV` (`crates/backlot-native/src/cr_skeleton.rs`).
- **Verified `SkeletonLayoutSpec` (`crSkeleton` / `crBoneData`):**
  - `CPed` → `fragInst` (`+0xB8` vtable lookup) → `fragCache` (`+0x128`) → `crSkeleton` (`+0x160`)
  - `crBoneData::m_Name` at **`+0x30`** (null-terminated ASCII pointer), `crBoneData::m_Id` (`u16`) at **`+0x4A`**
- **Verified `CrFrameLayoutSpec` (Stage-1 Pre-IK DOF Hooks):**
  - Discoverable and verifiable offline via `backlot-cli disasm-pe <pe_dump> --verify-cr-frame`:
    - `crmtNodeExpressions::Task`
    - `crmtNodeExpression::Task`
    - `crmtMotionTree::PoseTask`
- **Verified `RagdollBoundsLayoutSpec` (Live Auto-Capsule Calibration):**
  - `fragCache` → `phBoundComposite` at **`+0x158`**, `phBound::m_Type` at **`+0x10`** (`composite = 6`, `capsule = 1`)
  - `phBoundComposite::m_Bounds` at **`+0x70`**, `m_CurrentMatrices` at **`+0x78`**, `m_NumBounds` (`u16`) at **`+0x9A`**
  - `phBoundCapsule::m_CapsuleRadius` (`f32`) at **`+0x2C`**, `m_CentroidOffset` at **`+0x40`**
- **Native call context:** RAGE `scrNativeCallContext` places `m_OutVectors[4]` at `+0x20` and `m_VectorResults[4]` at `+0x40`; native `ScrVector3` is **24 bytes** (`ALIGN8 x, y, z`), `i32` arguments zero-extend to `u64`, and strings are UTF-8 (`VAR_STRING(10, "LITERAL_STRING", ...)` for unlocalized HUD/prompt text).
- **Script fiber affinity:** Natives and pool walkers must only run on the game script fiber (`ScriptFiberToken`).
