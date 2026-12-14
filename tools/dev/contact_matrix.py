"""Compare two Backlot CLI builds on identical local packs and body matrices."""
import argparse
import json
import math
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
PACKS = {"tonic-care": ("tonic-care", 25), "corridor-qa": ("corridor-qa", 25),
         "custom-body-qa": ("custom-body-qa", 75), "floss-emote": ("floss", 5)}
STAGE = ["--stage1-ik", "--canonical-pelvis"]
VARIANTS = {"default": [], "stage1": STAGE, "preview": STAGE + ["--blend-clearance"]}
METRICS = ("max_unexpected_penetration_mm", "max_expected_contact_squish_mm",
           "max_hovering_pin_gap_mm", "max_foot_ground_penetration_mm", "max_ik_error_mm",
           "pole_flips", "max_angular_velocity_deg_s", "max_loop_seam_deg",
           "max_loop_seam_mm", "max_foot_skate_mm_s", "rom_violation_count")


def rows(report, expected):
    pairs = {}
    for scene in report["scenes"]:
        for p in scene["pairs"]:
            key = (scene["pack_id"], scene["scene_id"], p["initiator_build"], p["target_build"])
            if key in pairs or p["ticks_simulated"] < 1 or type(p["passed"]) is not bool:
                raise ValueError(f"duplicate or incomplete pair {key}")
            pairs[key] = p
    passed = sum(p["passed"] for p in pairs.values())
    if (len(pairs) != expected or report["total_pairs"] != expected
            or passed != report["passed_pairs"] or report["failed_pairs"] != expected - passed
            or report["passed"] is not (passed == expected)):
        raise ValueError("missing cases or inconsistent audit totals")
    return pairs


def compare(before, after, expected):
    a, b = rows(before, expected), rows(after, expected)
    if a.keys() != b.keys() or before["budgets"] != after["budgets"]:
        raise ValueError("case identity or audit budgets changed")
    for key, old in a.items():
        new = b[key]
        if new["ticks_simulated"] != old["ticks_simulated"]:
            yield f"{key} duration changed"
        if old["passed"] and not new["passed"]:
            yield f"{key} newly failing"
        if new["hand_clearance_depth_clamped"] and not old["hand_clearance_depth_clamped"]:
            yield f"{key} new clearance clamp"
        for name in METRICS + ("min_hand_to_entry_clearance_mm",):
            x, y = old[name], new[name]
            if name.startswith("min_") and x is None and y is None:
                continue
            if x is None or y is None or not (math.isfinite(x) and math.isfinite(y)):
                yield f"{key} invalid or changed coverage for {name}"
            elif (y < x if name.startswith("min_") else y > x):
                yield f"{key} {name} {x} -> {y}"


def audit(executable, path, flags, output):
    run = subprocess.run([executable, "audit", path, "--matrix", "full", *flags,
                          "--format", "json", "--out-report", output], cwd=ROOT,
                         stdout=subprocess.DEVNULL, check=False)
    report = json.loads(output.read_bytes())
    if run.returncode != (0 if report["passed"] else 1):
        raise RuntimeError(f"exit code and verdict disagree for {path}")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    changed = total = failing = 0
    with tempfile.TemporaryDirectory() as cache:
        for folder, (pack, count) in PACKS.items():
            path = ROOT / "showcase/phase1-pocs" / folder / "packs" / ("backlot.poc." + pack)
            for mode, flags in VARIANTS.items():
                name = f"{folder}-{mode}"
                a, b = [audit(exe.resolve(), path, flags, Path(cache) / f"{name}-{side}.json")
                        for side, exe in enumerate((args.baseline, args.candidate))]
                diffs = list(compare(a, b, count))
                total += count
                changed += len(diffs)
                failing += b["failed_pairs"]
                print(f"{name} {a['passed_pairs']} -> {b['passed_pairs']} passing of {count}", flush=True)
                for line in diffs:
                    print("  " + line)
    print(f"{total} cases, {failing} failing candidate cases, {changed} regressions or coverage changes")
    return int(changed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
