"""Compare two Backlot CLI builds on identical local packs and body matrices."""
import argparse
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

import contact_signoff as signoff

ROOT = Path(__file__).resolve().parents[2]
PACKS = {"tonic-care": ("tonic-care", 25), "corridor-qa": ("corridor-qa", 25),
         "custom-body-qa": ("custom-body-qa", 75), "floss-emote": ("floss", 5)}
STAGE = ["--stage1-ik", "--canonical-pelvis"]
VARIANTS = {"default": [], "stage1": STAGE, "preview": STAGE + ["--blend-clearance"]}
BUILDS = ('5\'0" Skinny', '5\'10" Average', '6\'2" Muscular', '5\'11" Heavy', '6\'5" Average')
COUNTS = ("pole_flips", "rom_violation_count")
MAXIMA = ("max_unexpected_penetration_mm", "max_expected_contact_squish_mm",
          "max_hovering_pin_gap_mm", "max_foot_ground_penetration_mm", "max_ik_error_mm",
          "max_angular_velocity_deg_s", "max_loop_seam_deg", "max_loop_seam_mm",
          "max_foot_skate_mm_s")
CLEARANCE = "min_hand_to_entry_clearance_mm"
METRICS = MAXIMA + COUNTS + (CLEARANCE,)
BUDGETS = MAXIMA + ("min_elbow_flex_deg", "max_elbow_flex_deg", "min_knee_flex_deg",
                     "max_knee_flex_cap_deg", "max_shoulder_angle_deg", "max_spine_bend_deg")


def expected_pairs(path, count):
    with (path / "manifest.toml").open("rb") as source:
        manifest = tomllib.load(source)
    expected = set()
    for scene in manifest["scenes"]:
        clips = [path / c["bclip_path"] for n in scene["nodes"] for c in n["clips"]]
        if not clips or any(not clip.is_file() or not clip.stat().st_size for clip in clips):
            raise ValueError(f"missing motion for {scene['id']}")
        targets = BUILDS if len(scene["roles"]) > 1 else ("(solo)",)
        expected.update((scene["id"], i, t) for i in BUILDS for t in targets)
    if manifest["pack"]["id"] != path.name or len(expected) != count:
        raise ValueError("unexpected pack identity or matrix size")
    return expected


def number(value):
    return type(value) in (int, float) and math.isfinite(value)


def check_count(data, key, expected):
    if type(data[key]) is not int or data[key] != expected:
        raise ValueError(f"inconsistent {key}, expected {expected}")


def check_settings(data, mode):
    flags = VARIANTS[mode]
    for key, flag in [("stage1_ik_layer", "--stage1-ik"), ("canonical_pelvis", "--canonical-pelvis"),
                      ("blend_clearance", "--blend-clearance")]:
        if data[key] is not (flag in flags):
            raise ValueError(f"unexpected {key} setting for {mode}")


def check_pair(pair, fps):
    ticks = pair["ticks_simulated"]
    if type(ticks) is not int or ticks < 1 or not pair["keyframes"]:
        raise ValueError("missing simulation or keyframes")
    # AuditReport does not record fps. Verify the actual mock clock on each pair.
    last = 0
    for frame in pair["keyframes"]:
        tick, time = frame["tick"], frame["time_sec"]
        if (type(tick) is not int or not last < tick <= ticks or not number(time)
                or not math.isclose(time, tick / fps, rel_tol=1e-6)):
            raise ValueError(f"inconsistent keyframe timing for {fps} Hz")
        last = tick
    issues = pair["issues"]
    if (not isinstance(issues, list) or any(not isinstance(i, str) or not i for i in issues)
            or pair["passed"] is not (not issues)
            or type(pair["hand_clearance_depth_clamped"]) is not bool):
        raise ValueError("invalid verdict, issues or clearance flag")
    for name in METRICS:
        value = pair[name]
        if name == CLEARANCE and value is None:
            continue
        if (not number(value) or (name != CLEARANCE and value < 0)
                or (name in COUNTS and type(value) is not int)):
            raise ValueError(f"invalid {name}")
    return {k: pair[k] for k in ("passed", "ticks_simulated", "issues",
                                 "hand_clearance_depth_clamped", *METRICS)}


def rows(report, expected, pack, mode, fps, plans=None):
    if report["mode"] != "full":
        raise ValueError("expected full matrix")
    check_settings(report, mode)
    budgets = report["budgets"]
    if (type(budgets["allow_pole_flips"]) is not bool
            or any(not number(budgets[k]) or budgets[k] < 0 for k in BUDGETS)):
        raise ValueError("invalid audit budgets")
    check_count(report, "total_scenes", len(report["scenes"]))
    profiles, pairs = {}, {}
    for scene in report["scenes"]:
        check_settings(scene, mode)
        sid, profile = scene["scene_id"], scene["profile"]
        if (scene["pack_id"] != pack or sid in profiles or not scene["pairs"]
                or not isinstance(profile, str) or not profile):
            raise ValueError(f"invalid or duplicate scene {sid}")
        profiles[sid] = profile
        passed = 0
        for p in scene["pairs"]:
            key = (sid, p["initiator_build"], p["target_build"])
            if key in pairs or key not in expected:
                raise ValueError(f"duplicate or unexpected pair {key}")
            try:
                pairs[key] = check_pair(p, fps)
                if plans is not None:
                    pairs[key]["evidence"] = signoff.evaluate(p, fps, plans[sid])
            except (KeyError, ValueError) as error:
                raise ValueError(f"{key} {error}") from error
            passed += p["passed"]
        check_count(scene, "total_pairs", len(scene["pairs"]))
        check_count(scene, "passed_pairs", passed)
        if scene["passed"] is not (passed == len(scene["pairs"])):
            raise ValueError(f"inconsistent scene verdict {sid}")
    if pairs.keys() != expected:
        raise ValueError(f"missing pairs: {sorted(expected - pairs.keys())}")
    passed = sum(p["passed"] for p in pairs.values())
    check_count(report, "total_pairs", len(expected))
    check_count(report, "passed_pairs", passed)
    check_count(report, "failed_pairs", len(expected) - passed)
    if report["passed"] is not (passed == len(expected)):
        raise ValueError("inconsistent audit verdict")
    return pairs, profiles, budgets


def compare(old, new):
    if old["passed"] and not new["passed"]:
        yield "newly failing"
    if new["hand_clearance_depth_clamped"] and not old["hand_clearance_depth_clamped"]:
        yield "new clearance clamp"
    for name in METRICS:
        x, y = old[name], new[name]
        if x is not None and y is not None and (y < x if name == CLEARANCE else y > x):
            yield f"{name} {x} -> {y}"
    # Contact-specific limits can fail even if the maximum over all contacts is unchanged.
    old_rules = {issue.split(" = ")[0] for issue in old["issues"]}
    for issue in new["issues"]:
        if issue.startswith("contact rule squish ") and issue.split(" = ")[0] not in old_rules:
            yield f"new {issue}"


def summary(cases):
    stats = dict(total=len(cases), regression_cases=0, coverage_changes=0)
    for side in ("baseline", "candidate"):
        passed = sum(c[side]["passed"] for c in cases)
        stats[side] = dict(passing=passed, failing=len(cases) - passed)
    stats["regression_cases"] = sum(bool(c["regressions"]) for c in cases)
    stats["coverage_changes"] = sum(bool(c["coverage"]) for c in cases)
    return stats


def compare_group(before, after, pack, mode, fps):
    a, profiles, budgets = before
    b, new_profiles, new_budgets = after
    if profiles != new_profiles or budgets != new_budgets:
        raise ValueError("scene profile or audit budgets changed")
    cases = []
    for sid, initiator, target in sorted(a):
        key = (sid, initiator, target)
        old, new = a[key], b[key]
        coverage = []
        if "evidence" in new:
            for field in ("role_tuple", "first_tick", "last_tick"):
                if old["evidence"][field] != new["evidence"][field]:
                    coverage.append(f"{field} changed")
        if new["ticks_simulated"] != old["ticks_simulated"]:
            coverage.append("duration changed")
        if (old[CLEARANCE] is None) != (new[CLEARANCE] is None):
            coverage.append("clearance lost" if new[CLEARANCE] is None else "clearance gained")
        cases.append(dict(scene_id=sid, initiator_build=initiator, target_build=target,
                          baseline=old, candidate=new, regressions=list(compare(old, new)),
                          coverage=coverage))
    metrics = {}
    for name in METRICS:
        reduce = sum if name in COUNTS else min if name == CLEARANCE else max
        values = [[p[name] for p in rows.values() if p[name] is not None] for rows in (a, b)]
        x, y = [reduce(v) if v else None for v in values]
        delta = y - x if x is not None and y is not None else None
        metrics[name] = dict(baseline=x, candidate=y, delta=delta,
                             measured=[len(v) for v in values])
    return dict(pack_id=pack, mode=mode, fps=fps, profiles=profiles, metrics=metrics,
                summary=summary(cases), cases=cases)


def unique_fields(fields):
    result = dict(fields)
    if len(result) != len(fields):
        raise ValueError("duplicate JSON field")
    return result


def audit(executable, path, mode, fps, expected, plans=None):
    # Release each large pose report before launching the next process.
    with tempfile.TemporaryDirectory() as cache:
        output = Path(cache) / "audit.json"
        run = subprocess.run([executable, "audit", path, "--matrix", "full", *VARIANTS[mode],
                              *(["--contact-trace"] if plans is not None else []),
                              "--fps", str(fps), "--format", "json", "--out-report", output],
                             cwd=ROOT, stdout=subprocess.DEVNULL, check=False)
        if not output.is_file():
            raise ValueError(f"no audit report (exit {run.returncode})")
        report = json.loads(output.read_bytes(), object_pairs_hook=unique_fields)
        if run.returncode != (0 if report["passed"] else 1):
            raise ValueError("exit code and verdict disagree")
        return rows(report, expected, path.name, mode, fps, plans)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--fps", nargs="+", type=int, choices=(30, 60, 120), action="extend")
    parser.add_argument("--out-report", type=Path)
    parser.add_argument("--signoff", action="store_true", help="require all clocks and evaluate contact bands")
    parser.add_argument("--bands", type=Path, help="override the signoff TOML")
    parser.add_argument("--out-markdown", type=Path)
    args = parser.parse_args(argv)
    if args.bands and not args.signoff:
        parser.error("--bands requires --signoff")
    rates = sorted(args.fps or (signoff.RATES if args.signoff else [60]))
    if len(set(rates)) != len(rates):
        parser.error("duplicate simulation rate")
    groups = []
    report = dict(schema_version=1, fps=rates, matrix="full", groups=groups,
                  expected_cases=sum(c for _, c in PACKS.values()) * len(VARIANTS) * len(rates))
    context = "signoff"
    try:
        if args.signoff:
            report["schema_version"] = 2
            if tuple(rates) != signoff.RATES or set(VARIANTS) != set(signoff.MODES):
                raise ValueError("signoff requires default, stage1 and preview at 30, 60 and 120 Hz")
            policy = args.bands or Path(__file__).with_name("contact_signoff.toml")
            bands = signoff.load_bands(policy)
            report["surface_budgets"] = signoff.load_surface_budgets(policy)
        for folder, (pack, count) in PACKS.items():
            path = ROOT / "showcase/phase1-pocs" / folder / "packs" / ("backlot.poc." + pack)
            context = folder
            expected = expected_pairs(path, count)
            plans = signoff.plans(path, bands) if args.signoff else None
            for fps in rates:
                for mode in VARIANTS:
                    name = f"{folder}-{mode}-{fps}Hz"
                    context = name + " baseline"
                    before = audit(args.baseline.resolve(), path, mode, fps, expected, plans)
                    context = name + " candidate"
                    after = audit(args.candidate.resolve(), path, mode, fps, expected, plans)
                    group = compare_group(before, after, path.name, mode, fps)
                    if report.setdefault("budgets", before[2]) != before[2]:
                        raise ValueError("audit budgets changed across groups")
                    groups.append(group)
                    stats = group["summary"]
                    print(f"{name} {stats['baseline']['passing']} -> "
                          f"{stats['candidate']['passing']} passing of {count}", flush=True)
                    for case in group["cases"]:
                        for reason in case["regressions"] + case["coverage"]:
                            print(f"  {case['scene_id']} {case['initiator_build']} -> "
                                  f"{case['target_build']} {reason}")
        if args.signoff:
            context = "signoff"
            if bands:
                raise ValueError(f"unused bands {sorted(bands)}")
            report["signoff"] = signoff.summarize(groups, ["backlot.poc." + p for p, _ in PACKS.values()])
    except (OSError, KeyError, IndexError, ValueError, TypeError, OverflowError) as error:
        reason = error.strerror if isinstance(error, OSError) else str(error)
        report["error"] = f"{context}: {reason}"
        print(f"Unverifiable comparison: {report['error']}", file=sys.stderr)
    stats = report["summary"] = summary([c for g in groups for c in g["cases"]])
    changed = stats["regression_cases"] or stats["coverage_changes"]
    if "signoff" in report:
        changed = changed or report["signoff"]["approved"]["breaches"]
        for status, counts in report["signoff"].items():
            print(f"{status} band breaches {counts['breaches']}/{counts['evaluated']}")
    invalid = "error" in report or stats["total"] != report["expected_cases"]
    report["status"] = "invalid" if invalid else "changed" if changed else "clean"
    print(f"{stats['total']}/{report['expected_cases']} cases compared, "
          f"{stats['candidate']['failing']} failing candidate cases, "
          f"{stats['regression_cases']} regressed cases, "
          f"{stats['coverage_changes']} cases with coverage changes")
    if args.out_markdown:
        try:
            args.out_markdown.parent.mkdir(parents=True, exist_ok=True)
            args.out_markdown.write_text(signoff.markdown(report), encoding="utf-8")
        except OSError as error:
            print(f"Cannot write Markdown: {error}", file=sys.stderr)
            return 2
    if args.out_report:
        try:
            data = json.dumps(report, sort_keys=True, separators=(",", ":"), allow_nan=False)
            args.out_report.parent.mkdir(parents=True, exist_ok=True)
            args.out_report.write_bytes((data + "\n").encode())
        except (OSError, ValueError) as error:
            print(f"Cannot write report: {error}", file=sys.stderr)
            return 2
    return 2 if invalid else int(bool(changed))


if __name__ == "__main__":
    raise SystemExit(main())
