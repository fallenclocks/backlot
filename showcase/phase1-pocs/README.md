# Backlot Phase 1 Live PoCs (`rdr2_testbed` + Headless CI)

Three self-contained proof-of-life mods validating Backlot's Phase 1 native RDR2 core end-to-end:

1. **`freecam/`** (`backlot.poc.freecam` + `freecam/plugin.lua`)
   - **Hotkey:** `F2` (`0x71`, avoiding RDR2's built-in `F6` Photo Mode pause) toggles free-orbit scripted camera mode (`CREATE_CAM_WITH_PARAMS`, `SET_CAM_COORD`, `POINT_CAM_AT_COORD`, `RENDER_SCRIPT_CAMS`, `DISABLE_ALL_CONTROL_ACTIONS`).
   - **UI:** Registers a `Freecam PoC` tab in `BacklotMenu` (`[F4]` in DX12 overlay) with live toggle and FOV (`40..110`) / speed sliders.

2. **`floss-emote/`** (`backlot.poc.floss` + `floss-emote/plugin.lua`)
   - **Custom Clip Pipeline:** Generated from a multi-frame BVH via `tools/blender/backlot_export.py --convert-bvh` into `clips/floss_initiator.bclip` and `manifest.toml` using RDR2 `BoneIdMap::rdr2_rage8()` and wait-free `CrSkeletonWriteQueue` (`RageMat34V`) pose injection.
   - **Hotkey & Radial:** `F7` (`0x76`) or `"Floss Emote"` radial wheel slice triggers `host.queue_trigger_scene("backlot.poc.floss:floss_dance", { player }, "open_ground")`.

3. **`gameplay-sandbox/`** (`gameplay-sandbox/plugin.lua`)
   - **Systems Exercised:** Cash adjustment telemetry (`MONEY_*`), weapon loadout (`GIVE_DELAYED_WEAPON_TO_PED`), single-player vehicle stream/spawn (`CREATE_VEHICLE` with `isNetwork = false`), shocking/game event injection (`host.inject_game_event`), input override (`on_input_override`), and `BacklotMenu` tab actions bound to `F8` (`0x77`).

4. **`tonic-care/`** (`backlot.poc.tonic-care` + `tonic-care/plugin.lua`)
   - **Systems Exercised:** 2-actor face-to-face paired choreography (`pair_align_facing = true`, standing initiator + target kneeling squarely on both knees), live RDR2 prop streaming & bone attachment (`p_bottlemedicine01x` on `SKEL_R_Hand` with single-player `isNetwork = false` and collision disabled), oral contact corridor (`tonic_vial_tip` -> `mouth_entry`), and cross-game `@role:face.*` (`FB_*` / `FACIAL_*`) soft-tissue jaw opening, lip parting, and cheek bulge/spring bounce in Stage 2 `PostFacialAndHelper`.
   - **Hotkey & Radial:** `F11` (`0x7A`), `"Frontier Tonic Care"` radial wheel slice, or `Tonic Care PoC` tab in `BacklotMenu` (`[F4]`) pairs Arthur with the focused or nearest NPC within 8 m.

## Validate Locally

```bash
cargo run -p backlot-cli -- lint showcase/phase1-pocs/freecam/packs/backlot.poc.freecam/manifest.toml --format json
cargo run -p backlot-cli -- lint showcase/phase1-pocs/floss-emote/packs/backlot.poc.floss/manifest.toml --format json
cargo run -p backlot-cli -- lint showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml --format json
cargo run -p backlot-cli -- audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --matrix fast --format json
cargo run -p backlot-cli -- conformance showcase/phase1-pocs/freecam/plugins/freecam/plugin.lua --format json
cargo run -p backlot-cli -- conformance showcase/phase1-pocs/floss-emote/plugins/floss-emote/plugin.lua --format json
cargo run -p backlot-cli -- conformance showcase/phase1-pocs/gameplay-sandbox/plugins/gameplay-sandbox/plugin.lua --format json
cargo run -p backlot-cli -- conformance showcase/phase1-pocs/tonic-care/plugins/tonic-care/plugin.lua --format json
```
