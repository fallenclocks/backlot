---
title: "Skyrim preview in Story Mode"
description: "Fit the player and a nearby NPC, preview a paired motion and restore both actors in RDR2 Story Mode."
---

Try the built-in fits immediately or prepare your own files before launching RDR2. Body sets and motion packs work independently.

- **offline-only** — The pickers convert local assets. Imported geometry stays offline.
- **wired-but-unverified** — F4 can request native fits and paired playback. This workflow needs in-game testing. Other live features are unchanged.

Use [Backlot in Story Mode](/start/player-guide/) with two adult actors. For conversion, use Windows Python 3.11+ with Tk, NumPy 2.x for both pickers and SciPy for motion. Windows tar handles RAR and 7z. Use trusted files you have permission to convert. Keep sources, settings and exports private.

## Prepare an optional body set

Double-click `tools/blender/import_skyrim_parts.pyw`. Each set needs a body, hands and feet from the same build and weight.

1. Pick **Female** or **Male**, then **Choose body…**. Open the archive and confirm the three shapes in order.

   | Archive | Set | Body, hands and feet |
   | --- | --- | --- |
   | UBE SE 2.0 RAR | Female, UBE SE 2.0 Release | `BaseShape`, `Hands`, `Feet` |
   | HIMBO V5 Core 7z | Male, character assets, weight 0 or 1 | `HIMBO - Body HP`, `HIMBO - Hands`, `HIMBO - Feet` |

2. Use **Choose skeleton…** with a trusted BodySlide and Outfit Studio archive. Select `skeleton_female_sse.nif` for UBE or `skeleton_male_sse.nif` for HIMBO.
3. Keep **Fit hands to rig** enabled and click **Check set**. Review wrist and ankle gaps. UBE Release may require **Merge helper weights** and **Remove zero-area faces**. These discard independent helper motion and degenerate triangles.
4. Keep the parent folder at `%LOCALAPPDATA%\Backlot\user\bodies`. Enter a fresh name and click **Save new set**. Repeat for each build, saving `UBE-Release`, `HIMBO0` and `HIMBO1` separately. Each folder should contain `body.bmesh`, `hands.bmesh` and `feet.bmesh`.

TNG 4.2.7 lacks matching hands. Separate attachments can require unsupported joints. Leave them out of this preview.

## Prepare a paired motion

1. Double-click `tools/blender/import_skyrim_scene.pyw`. Open a local Billyy OStim ZIP and search for `BillyySheadpats1_1`. Choose one speed, starting at 0.
2. Select XP32 Extended 7z for the HDT rigs or supply both loose male and female skeleton HKX files. Choose a trusted local PyNifly reader folder containing `anim_skyrim.py` and its dependencies. Export runs that code with your permissions.
3. Choose a private output folder outside `Backlot/packs`. For Billyy scale tracks, enable **Bake affine centers**. This approximates joint centers and can lose scale or shear. For mature material only, check **Classify this take as mature** after selecting the take.
4. Click **Export offline**. Review `report.json` beside `pack/`. Look for `tpose_reference` set to `true` under both `roles.initiator` and `roles.target`. Successful conversion alone cannot guarantee hand contact or alignment.
5. Click **Copy exported pack** and select the existing game folder `Backlot/packs`. Confirm the new scene folder contains a manifest and two clips. Leave the report outside the game.

## Fit the player and NPC

Use **Tab** and **Shift+Tab** or **[** and **]** to switch F4 tabs. Press **Enter** to activate a row.

1. Start Story Mode and find a flat, clear area with an idle adult NPC within 8 m. Open **F4 → Bodies**.
2. Cycle **Next fit** to **Broad**, **Lean**, **Athletic** or a saved set. Choose **Apply to player**. The signed percentages show the selected fit. **Requested** means the command went out. **Queued** means the native layer is published. **Scales written** means the animation worker checked all five bone scales on the current skeleton. This does not confirm a visible change or a mesh swap.
3. Cycle **Next NPC** and check the displayed number and distance. Choose **Next fit** again for a different build, then **Apply to NPC**.

For a temporary partner in Story Mode, stand on open ground. In **Bodies**, scroll to **Spawn woman** or **Spawn man** and press **Enter**. Restore any existing NPC fit first. Backlot requests one generic adult townsperson, places them in front of you and asks them to stand still between scenes. Wait for **Selected** and a number on **Remove test actor**. Backlot selects the spawned actor for **Apply to NPC** and **Use selected pair**. **Next NPC** stays locked until you remove the test actor.

After playback ends or you cancel it, choose **Remove test actor**. This action also cancels a pending spawn. It checks the actor's identity before deleting anything. If it reports a busy actor, wait for the scene to release the actor and try again. If Backlot cannot verify ownership, it will refuse to delete the NPC. Remove the actor before saving or reloading. These controls require the DirectRage backend and remain **wired-but-unverified**.

Once **Scales written** appears, select **Remove player clothing** or **Remove NPC clothing** and press **Enter**. The row shows how many items came off or why Backlot stopped. The local log records the result under `fitting_clothes`. **Check outfits** runs a read-only check. To request removal with the next fit instead, press **Enter** on **Remove clothing on Apply** before applying the fit. The request expires after one use.

The local `logs/backlot.log` file also records `test_actor`, `body_fit`, `outfit_capture` and `preview_scene` events. These can contain fit and scene names. Review them before sharing.

**Dress player** and **Dress NPC** put back each actor's original outfit while keeping their fit. Preview requests dressing before playback. Manual fitting is independent of a scene's rating.

The fitting check covers 21 clothing categories. Backlot leaves native upper and lower body layers, gear and jewelry in place. It checks these layers for changes without trying to reapply them as clothing. For garments with variants, the reported state must match an available variant. Missing or conflicting outfit data blocks removal. Use a spare save. If you see **Retry restore**, stay out of scenes and use the corresponding Dress action again. Retail behavior is **wired-but-unverified**.

For a verified textured import, choose **Inspect mesh** in **Bodies** to see a DX12 view of the forearm and hand. Press it again for the shin and foot, then again to close. **Rotate mesh** turns the view 30 degrees. **Next fit** changes the displayed package without applying a fit. These static samples use the package's original UVs and diffuse textures, up to 2048 pixels per side. The inspector needs at least 852 × 530 pixels. Standalone fits and neutral packages have no texture preview.

**Apply** still adjusts the native chest, upper arms and thighs by at most ±6%. The inspector draws separately from the character. **Check outfits** reports the current upper and lower body tags on two consistent reads and records their hashes under `outfit_capture`. A plus means the tag is present. A minus indicates an absent tag. Neither confirms a mesh swap.

The mesh rows below are off by default. To try them, create `%LOCALAPPDATA%\Backlot\user\native-bodies.toml` containing the single line `enabled = true`, then restart the game. Without that file each mesh row answers **Native bodies are off** and Backlot makes no game call for it. Delete the file to turn the rows off again. Any failure keeps the vanilla body and writes the reason to the `native_body` log. This switch is **wired-but-unverified**.

**Check mesh assets** in **Bodies** checks the selected textured package without choosing an NPC or changing an outfit. It records Backlot's catalog status and four game texture lookups in the `native_mesh` log. **Texture controls inconclusive** means the game did not return the expected answers for the control dictionaries. **Both dictionaries found. Mesh unverified** still leaves the geometry and in-game appearance unconfirmed.

The experimental **Apply player mesh** and **Apply NPC mesh** actions require **Remove clothing on Apply** to be off. Backlot looks for a separate actor of the same model who already wears both matching body parts and textures. **No matching wearer** means the check found no such actor. **Catalog only** means the local files matched. A prepared package also needs both texture dictionaries to be visible in the game. A failed check leaves the target unchanged.

Backlot cannot load new assets into RDR2 on its own yet. **Pending** means the game has time to update. **Tags verified** means Backlot read both expected body slots and confirmed the rest of the outfit stayed the same. Visual fit still needs a separate check. **Restore player mesh** and **Restore NPC mesh** act independently.

## Cast, swap and play

Imported `shared_origin` scenes require **Bodies → Use selected pair** and a complete measured pose for both actors. If either pose disappears, playback stops. Wait for both rigs to recover and select the pair again.

1. Choose **Use selected pair** in **Bodies** to open **Preview**. Cycle **Scene** to your installed take. Check **Initiator** (source actor 0) and **Target** (source actor 1).
2. Use **Swap roles** to exchange parts while keeping your selected pair. Cycling **Initiator** or **Target** individually clears that explicit selection. Use **Bodies → Use selected pair** again to recover it.
3. Choose **Play**. Both actors share an open-ground placement and a synchronized timeline. Check where their hands and feet land.
4. Let the scene end or choose **Cancel**. Both actors keep their fits either way. In **Bodies**, use **Restore player** and **Restore NPC** to clear them.

Marking a take mature keeps clothing on by default. For an explicitly adult take, choose **Allow temporary removal of both coats** last before export (`--adult --temporary-coats`). Changing the take, source, rating or bake setting clears this option.

In F4, choose **Temporary coats** for one play. **Cancel** clears the request even before playback starts. Changing the cast, scene or role order also clears it. Only coats are currently eligible for scene-driven changes. If Backlot cannot confirm exact outfit recovery for both actors, both stay dressed. **Retry outfits** means recovery is unresolved and another scene cannot start yet.

For more reliable hand contact, choose adults of similar heights because passing the collision audit cannot guarantee that hands will reach when heights differ greatly.

## If something goes wrong

- **Missing fit** — Check for one folder level between `bodies` and `body.bmesh`. Use a simple name such as `HIMBO0`, restart the game and try **Next fit** again.
- **No scene** — Check for an extra nested `pack/` directory. Restart after installing. Preview needs a two-actor open-ground scene.
- **Missing - reselect** or **An actor is busy** — Cancel any preview, move closer on level ground, wait for the NPC to finish their activity and select the pair again.
- **Hands miss** — Check role order, both rigs and the scale bake. Record any remaining gap with the take, speed and fits you used.
