"""Read-only inspection for stored v2 reports. The CLI owns the replay verdict."""
import argparse
import json
import math
from pathlib import Path
import subprocess

from contact_drift import number, obj, pose_sample, positive, vector


def inspect(report):
    previous = binding = reference = None
    samples = report.get("probe_samples")
    for item in samples if isinstance(samples, list) else ():
        sample = obj(item)
        tick, seq = sample.get("tick"), sample.get("trace_seq")
        obs = obj(sample.get("observation"))
        arm = obj(obs.get("arm"))
        solve = obj(obs.get("solver_contact"))
        diag = obj(arm.get("diagnostic"))
        gap = sample.get("prop_tip_to_mouth_error_mm")
        state, pair, point = pose_sample(report, sample)
        stamp = (tick, seq) if positive(tick) and positive(seq) else None
        discontinuous = previous is not None and stamp != (previous[0] + 1, previous[1] + 1)
        if state == "measured":
            if binding is not None and pair != binding:
                state = "stale"
            elif previous and (tick <= previous[0] or seq <= previous[1]):
                state = "stale"
            elif not number(gap) or gap < 0:
                state = "invalid"

        measured = state == "measured"
        if not measured or discontinuous:
            reference = None
        drift = None
        if measured:
            binding = pair
            if reference is None:
                reference = (tick, point)
            else:
                drift = math.dist(reference[1], point) * 1000
        previous = stamp

        # The corridor estimator can use open-loop or hybrid geometry. An arm
        # diagnostic describes the selected arm solve only. There is no
        # per-contact arm anchor ID, so never subtract it from a prop endpoint.
        radial = solve.get("radial_offset_m")
        target, solved = diag.get("target_world_m"), diag.get("solved_world_m")
        residual = (math.dist(target, solved) * 1000
                    if measured and vector(target) and vector(solved) else None)
        clamp = arm.get("wrist_clamped")
        clearance = sample.get("obstacle_clearance_mm")
        twist, swing = diag.get("twist_excess_deg"), diag.get("swing_excess_deg")
        yield {
            "tick": tick if positive(tick) else None, "state": state, "source": "recorded_post_command",
            "discontinuous": discontinuous,
            "requested_gap_mm": 0, "observed_error_mm": gap if measured else None,
            "obstacle_clearance_mm": clearance if measured and number(clearance) else None,
            "solver_radial_mm": math.hypot(*radial) * 1000 if measured and vector(radial, 2) else None,
            "solver_radial_source": "corridor_estimate" if measured and vector(radial, 2) else None,
            "arm_solver_residual_mm": residual,
            "socket_reference_tick": reference[0] if reference else None,
            "socket_drift_mm": drift,
            "wrist_clamped": clamp if measured and type(clamp) is bool else None,
            "twist_excess_deg": twist if measured and number(twist) and twist >= 0 else None,
            "swing_excess_deg": swing if measured and number(swing) and swing >= 0 else None,
        }


def replay(cli, path, tick=None):
    run = subprocess.run([cli, "qa", "evaluate-live-report", path, "--scenario", "tonic-care",
                          "--strict", "--format", "json"], stdout=subprocess.PIPE, check=False)
    strict = json.loads(run.stdout)
    rows = list(inspect(obj(json.loads(path.read_text(encoding="utf-8-sig")))))
    valid = [r for r in rows if r["observed_error_mm"] is not None]
    worst = max(valid, key=lambda r: r["observed_error_mm"], default=None)
    comparisons = [r for r in valid if r["socket_drift_mm"] is not None]
    return {"ok": run.returncode == 0 and strict["ok"] is True, "strict": strict,
            "attempts": len(rows), "measured": len(valid),
            "discontinuities": [r["tick"] for r in rows if r["discontinuous"]],
            "clamped": sum(r["wrist_clamped"] is True for r in valid),
            "split_samples": sum(None not in (r["twist_excess_deg"], r["swing_excess_deg"])
                                 for r in valid),
            "socket_comparisons": len(comparisons),
            "worst_socket_drift": max(comparisons, key=lambda r: r["socket_drift_mm"], default=None),
            "worst": worst, "selection": [r for r in rows if tick is not None and r["tick"] == tick]}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("cli", type=Path)
    p.add_argument("report", type=Path)
    p.add_argument("--tick", type=int)
    args = p.parse_args()
    result = replay(args.cli.resolve(), args.report, args.tick)
    print(json.dumps(result, indent=2, allow_nan=False))
    raise SystemExit(0 if result["ok"] else 1)
