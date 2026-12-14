# Backlot review request — animation import, alignment and playback

Review this as a senior animation engineer. You can work from this brief alone. Please challenge the assumptions, rank likely causes and give us a plan we can disprove with measurements. Cite technical claims and mark hypotheses. You do not have the private clips, so specify what observations would change your ranking.

## The decision

What should we fix first so a two-person Skyrim import plays accurately on two ordinary RDR2 Story Mode characters? We want the player and a selected nearby NPC to keep their own bodies through role swaps, interruptions and scene exits. The first test must work in native outfits without a custom mesh loader. GTA VI comes next, subject to independent validation. Keep the solver usable headlessly and in Blender.

## What we have

A standalone importer converts authorized skeletal motion to two compact clips and a scene manifest without requiring Blender. Each role has a reference pose. An optional affine bake approximates joint centers for scale tracks and can lose scale or shear. The runtime uses a shared origin, measured target rigs, native limb lengths and one clock. It reserves both actors, pins the clips and sends both final poses before release. Backlot uses meters in a right-handed frame with +Z up, −Y forward and +X toward the character's left. There is an offline audit and a separate in-game pose application path.

The December 14 offline audit used 25 **ordered** combinations of five builds. Each count below is out of 25. The overlap budget was 15 mm for unexpected penetration. Keep the existing budgets while diagnosing the failure.

| Input | Default passes | Raw passes | Peak unexpected overlap, default / raw |
|---|---:|---:|---:|
| Original asymmetric timing control | 25 | 25 | 0 / 0 mm |
| Headpats 1_1 | 25 | 25 | 12.84 / 12.84 mm |
| Headpats 1_2 | 12 | 11 | 103.54 / 104.94 mm |
| Reimport of original take 241 | 0 | 0 | 240.80 / 240.72 mm |

The archived original lacked the required reference pose and never played. Its reimport ran and recorded zero range-of-motion violations despite the overlap. These are separate outcomes. Passing collision checks cannot establish hand contact. We have no synchronized retail proof for these imports.

## Questions to resolve

1. What does the near-equality of the raw and default failures tell us? How would you prove which solver stages actually ran, and distinguish an import error, a misplaced root, a bad collision proxy, an unexpressed intended contact and a solver defect?
2. Design a trace for the **first divergent frame**. Follow one timestamp from decoded source joints through clip readback, retargeting, staged scene, audit, native application and observed pose. Specify transforms, parent spaces, units, sample clocks and invariants for root, pelvis, head, hands and feet. How do we detect double root motion, role inversion or a late engine overwrite?
3. How should we preserve authored rhythm, asymmetry and weight shifts while adapting to unequal reach? Separate placement, motion warping, IK, joint limits, planted feet and coupled contacts. When should we reposition, select a compatible variation or decline? What should a failure report contain?
4. Propose a compact test matrix with reversed roles, previously unseen proportions, 30/60/120 Hz, hitches, missing poses, cancellation and the final sample. Separate target error, actual bone motion, visible surface contact and actor release. Count missing observations as failures.
5. Which fixes also carry forward to our release scenario? A standing giver passes one cup to a seated recipient across a table. The recipient takes it with both hands, drinks and sets it down. Explain grip overlap, support changes, continuity and cancellation without prescribing a second solver.

## Requested response

Start with the first experiment you would run tomorrow. Include a ranked hypothesis table with predicted observations and falsifiers, one example trace record, and three small implementation steps with acceptance checks. End with a single Story Mode checklist for the control and one supported import. Identify what still requires retail evidence. Leave asset registration and menu layout to their separate reviews.
