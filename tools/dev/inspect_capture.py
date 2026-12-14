"""Read-only inspection for stored v2 reports. The CLI owns the replay verdict."""
import argparse
import json
import math
from pathlib import Path
import subprocess


def inspect(report):
    previous = None
    for s in report["probe_samples"]:
        tick = s.get("tick")
        obs = s.get("observation") or {}
        arm = obs.get("arm") or {}
        solve = obs.get("solver_contact") or {}
        diag = arm.get("diagnostic") or {}
        gap = s.get("prop_tip_to_mouth_error_mm")
        state = "measured"
        if type(tick) is not int or tick <= 0 or not obs or not arm or not solve:
            state = "missing"
        elif (any(t != tick for t in (s.get("pose_tick"), s.get("obstacle_scan_tick"),
                                     obs.get("tick"), arm.get("tick"), solve.get("tick"),
                                     ((obs.get("pose") or {}).get("query") or {}).get("tick")))
              or any(s.get(k) != report.get(k, report["geometry"].get(k)) or not s.get(k) for k in
                     ("scene_id", "session_id", "target_raw", "target_generation",
                      "player_raw", "player_generation", "prop_raw", "attachment_seq"))):
            state = "stale"
        elif not s.get("coverage_complete") or s.get("ok") is not True:
            state = "incomplete"
        elif type(gap) not in (int, float) or not math.isfinite(gap) or gap < 0:
            state = "invalid"
        radial = solve.get("radial_offset_m")
        measured = state == "measured"
        yield {
            "tick": tick, "state": state, "source": "recorded_post_command",
            "discontinuous": previous is not None and tick != previous + 1,
            "requested_gap_mm": 0, "observed_error_mm": gap if measured else None,
            "obstacle_clearance_mm": s.get("obstacle_clearance_mm") if measured else None,
            "solver_radial_mm": math.hypot(*radial) * 1000 if measured and isinstance(radial, list)
                                and len(radial) == 2 and all(type(v) in (float, int) and math.isfinite(v)
                                                             for v in radial) else None,
            "wrist_clamped": arm.get("wrist_clamped") if measured else None,
            "twist_excess_deg": diag.get("twist_excess_deg") if measured else None,
            "swing_excess_deg": diag.get("swing_excess_deg") if measured else None,
        }
        previous = tick if type(tick) is int else None


def replay(cli, path, tick=None):
    run = subprocess.run([cli, "qa", "evaluate-live-report", path, "--scenario", "tonic-care",
                          "--strict", "--format", "json"], stdout=subprocess.PIPE, check=False)
    strict = json.loads(run.stdout)
    rows = list(inspect(json.loads(path.read_text(encoding="utf-8-sig"))))
    valid = [r for r in rows if r["observed_error_mm"] is not None]
    worst = max(valid, key=lambda r: r["observed_error_mm"], default=None)
    return {"ok": run.returncode == 0 and strict["ok"] is True, "strict": strict,
            "attempts": len(rows), "measured": len(valid),
            "discontinuities": [r["tick"] for r in rows if r["discontinuous"]],
            "clamped": sum(r["wrist_clamped"] is True for r in valid),
            "split_samples": sum(None not in (r["twist_excess_deg"], r["swing_excess_deg"])
                                 for r in valid),
            "worst": worst, "selection": [r for r in rows if r["tick"] == tick]}


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("cli", type=Path)
    p.add_argument("report", type=Path)
    p.add_argument("--tick", type=int)
    args = p.parse_args()
    result = replay(args.cli.resolve(), args.report, args.tick)
    print(json.dumps(result, indent=2, allow_nan=False))
    raise SystemExit(0 if result["ok"] else 1)
