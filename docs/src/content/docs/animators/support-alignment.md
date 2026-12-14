---
title: Align synchronized actors
description: Measure how height changes affect authored gaps and plan bounded root and hand corrections.
---

`backlot-cli align-motion` produces an **offline-only** placement plan. It samples a synchronized take in a shared scene coordinate system and measures how scaling each role changes the vector between each pair of anchors. A pair that starts a palm width apart should keep that space, including its direction. A changing gap stays a changing gap.

## Author a take

Save a manifest beside the clips. Paths are relative to the manifest. Use two to sixteen absolute, rest-basis BCLP clips with the same frame count, duration and sample rate. Bake root motion into the pelvis first. Each clip needs a pelvis track and each named anchor needs a track. A moving hand also needs its upper arm and forearm.

```json
{
  "actors": [
    {
      "clip": "seated.bclip",
      "settings": {
        "role": "seated", "scale": 0.95, "support": "fixed",
        "pivot_m": [0, 0, 0.52], "max_hand_m": 0.06
      }
    },
    {
      "clip": "standing.bclip",
      "settings": {
        "role": "standing", "scale": 1.05, "support": "floor",
        "pivot_m": [0.7, 0, 0], "max_root_m": 0.04
      }
    }
  ],
  "contacts": [
    {
      "a": { "role": "seated", "bone": "SKEL_R_Hand" },
      "b": { "role": "standing", "bone": "SKEL_L_Hand" },
      "weight": 1
    }
  ]
}
```

Use meters in the shared Z-up frame. Set `pivot_m` to the point that should stay put when scale changes, such as a seat or a point on the floor. Its default is the scene origin. Scaling is uniform about this point. Rest channels use the average canonical skeleton. Use full positional tracks when the original proportions matter. The solver cannot infer an omitted scene transform or a native animation underlay.

- `fixed` locks translation. Leave `max_root_m` at zero for a seat or a planted stance.
- `floor` permits one horizontal translation for the whole take. It cannot add vertical lift. This still allows horizontal movement of the starting stance.
- `free` permits one three-dimensional translation. Reserve it for actors without a supporting surface.

Both movement budgets default to zero. The root budget bounds translation length. The hand budget bounds each wrist displacement after the root correction. A scale of 1 preserves the original size. Supply one to 64 unique cross-role pairs of canonical body joints. Higher positive weights give a contact more influence. Each pair applies to the whole take, including approach and release. Split clips if the intended constraints change.

## Read the result

```powershell
backlot-cli align-motion take.json --format json --max-error-mm 5
```

The tool solves a weighted translation for the contact graph. If a proposal would increase any sample's gap error, it shortens that translation across the connected group. The hand pass computes a single reachable two-bone proposal per enabled wrist per frame. It checks the actual wrist and elbow positions, retracts conflicting proposals together and checks again.

The JSON plan includes `root_offsets_m`, absolute elbow and hand targets, and per-tick `before_mm` and `after_mm` arrays in contact order. Peak and RMS values are unweighted across all contacts and frames. Check `limited_root_count`, `rejected_hand_targets`, `worse_samples` and the residual errors. A constrained solution can still miss its target.

A valid plan exits with code 0 unless the residual peak exceeds the optional limit, which returns 1 and retains the plan. Invalid inputs return 2. The command leaves the clips unchanged. It does not validate body surfaces, prop geometry, collision, motion smoothness or rendered contact.
