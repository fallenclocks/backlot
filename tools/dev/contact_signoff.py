"""Offline evidence checks for full audit matrices."""
import math
import tomllib
from itertools import product

RATES = (30, 60, 120)
MODES = ("default", "stage1", "preview")


def finite(x):
    return type(x) in (int, float) and math.isfinite(x)


def vector(v, n=3):
    if not isinstance(v, list) or len(v) != n or not all(map(finite, v)):
        raise ValueError("invalid vector")
    return v


def transform(t):
    vector(t["position"])
    if not math.isclose(math.hypot(*vector(t["rotation"], 4)), 1, abs_tol=1e-4):
        raise ValueError("invalid quaternion")


def load_bands(path):
    with path.open("rb") as source:
        data = tomllib.load(source)
    bands = {}
    for b in data["band"]:
        key = (b["pack"], b["scene"])
        identity = (b["role"], b["node"], b["region"], b["start_sec"], b["end_sec"])
        if (not all(isinstance(x, str) and x for x in (*key, *identity[:3]))
                or b["status"] not in ("proposed", "approved")
                or not all(map(finite, (*identity[3:], b["max_mm"])))
                or not 0 <= b["start_sec"] < b["end_sec"] or b["max_mm"] < 0
                or identity in bands.setdefault(key, {})):
            raise ValueError(f"invalid or duplicate band {key} {identity}")
        if b["region"] != "pelvis_offset" and (
                b["channel"] not in ("pin", "effector") or type(b["bone"]) is not int
                or not 0 <= b["bone"] <= 65535):
            raise ValueError("invalid contact selector")
        bands[key][identity] = b
    return bands


SURFACE_KEYS = ("non_contact_min_clearance_mm", "vanilla_contact_gap_mm", "custom_contact_gap_mm",
                "custom_compression_mm", "custom_max_residual_area_mm2", "cpu_ms_per_scene_p95",
                "review_sample_cases")


def load_surface_budgets(path):
    """Validate the approved body-surface budgets; they are reported, not yet evaluated."""
    with path.open("rb") as source:
        b = tomllib.load(source)["surface_budgets"]
    ranges = [b[k] for k in ("vanilla_contact_gap_mm", "custom_contact_gap_mm", "custom_compression_mm")]
    if (b["status"] not in ("proposed", "approved") or set(b) - {"status", "approved_on", *SURFACE_KEYS}
            or not all(isinstance(r, list) and len(r) == 2 and all(map(finite, r))
                       and 0 <= r[0] <= r[1] for r in ranges)
            or not all(finite(b[k]) and b[k] > 0 for k in (
                "non_contact_min_clearance_mm", "custom_max_residual_area_mm2", "cpu_ms_per_scene_p95"))
            or type(b["review_sample_cases"]) is not int or b["review_sample_cases"] < 1):
        raise ValueError("invalid surface budgets")
    return b


def plans(path, bands):
    with (path / "manifest.toml").open("rb") as source:
        scenes = tomllib.load(source)["scenes"]
    result = {}
    for scene in scenes:
        sid = scene["id"]
        roles = [r["slot"] for r in scene["roles"]]
        rules = list(bands.pop((path.name, sid)).values())
        nodes = {n["id"] for n in scene["nodes"]}
        if (not roles or len(set(roles)) != len(roles) or sid in result
                or {b["role"] for b in rules} != set(roles)
                or any(b["node"] not in nodes for b in rules)):
            raise ValueError(f"incomplete role or node coverage for {sid}")
        result[sid] = roles, rules
    return result


def actors(frames, roles):
    owners = {}
    for frame in frames:
        seen = set()
        for pose in frame["poses"]:
            role = pose["role"]
            actor = pose["actor"]
            handle = (actor["raw"], actor["gen"])
            if (role in seen or not all(type(x) is int and x > 0 for x in handle)
                    or owners.setdefault(role, handle) != handle):
                raise ValueError("duplicate or inconsistent actor")
            seen.add(role)
            transform(pose["root"])
            bones = set()
            for bone, tf in pose["bones"]:
                if type(bone) is not int or bone in bones or not 0 <= bone <= 65535:
                    raise ValueError("invalid or duplicate bone")
                bones.add(bone)
                transform(tf)
            if not bones:
                raise ValueError("empty pose")
        if seen != set(roles) or len(set(owners.values())) != len(roles):
            raise ValueError("incomplete role tuple")
    return owners


def evaluate(pair, fps, plan):
    roles, rules = plan
    owners = actors(pair["keyframes"], roles)
    trace = pair["contact_trace"]
    if type(trace["fps"]) is not int or trace["fps"] != fps:
        raise ValueError("wrong trace clock")
    supports, contacts, nodes = {}, {}, {}
    for row in trace["supports"]:
        tick, role, node = row["tick"], row["role"], row["node"]
        if (type(tick) is not int or not 1 <= tick <= pair["ticks_simulated"]
                or role not in owners or (tick, role) in supports or nodes.setdefault(tick, node) != node):
            raise ValueError("duplicate or invalid support")
        if len(row["composed_feet_m"]) != 2:
            raise ValueError("missing foot observation")
        vector(row["composed_feet_m"][0])
        vector(row["composed_feet_m"][1])
        supports[tick, role] = 1000 * math.hypot(*vector(row["pelvis_offset_m"]))
    if (not nodes or max(nodes) - min(nodes) + 1 != len(nodes)
            or len(supports) != len(nodes) * len(roles)):
        raise ValueError("missing support observation")
    if pair["ticks_simulated"] - max(nodes) > 1:
        raise ValueError("truncated support trace")
    playing = set(nodes.values())
    for frame in pair["keyframes"]:
        if frame["node_id"] in playing and nodes.get(frame["tick"]) != frame["node_id"]:
            raise ValueError("keyframe missing from support trace")
    for row in trace["contacts"]:
        tick, role = row["tick"], row["role"]
        key = tick, role, row["channel"], row["bone"]
        actor, m = row["actor"], row["measurement"]
        if (type(tick) is not int or type(row["bone"]) is not int
                or row["channel"] not in ("pin", "effector") or key in contacts
                or nodes.get(tick) != row["node"] or (tick, role) not in supports
                or (actor["raw"], actor["gen"]) != owners[role]
                or m["source"] != "offline_fk" or not finite(row["weight"])
                or not 0 <= row["weight"] <= 1):
            raise ValueError(f"duplicate or invalid contact {key}")
        vector(row["target_world_m"])
        vector(row["source_offset_local_m"])
        if row["weight"] == 0 and m["state"] == "inactive":
            contacts[key] = None
            continue
        gap, requested, error = m["observed_gap_mm"], m["requested_gap_mm"], m["error_mm"]
        if (m["state"] not in ("measured", "unreachable") or row["weight"] == 0
                or not all(finite(x) and x >= 0 for x in (gap, requested, error))
                or not math.isclose(abs(gap - requested), error, abs_tol=1e-4, rel_tol=1e-6)):
            raise ValueError(f"missing or inconsistent measurement {key}")
        contacts[key] = error
    results = []
    for b in rules:
        # Times are relative to the first playing sample, inclusive at both ends.
        first = min(nodes) + math.ceil(b["start_sec"] * fps)
        last = min(nodes) + math.floor(b["end_sec"] * fps)
        if first > last or last > max(nodes):
            raise ValueError(f"incomplete window {b}")
        samples = []
        for tick in range(first, last + 1):
            value = (supports[tick, b["role"]] if b["region"] == "pelvis_offset"
                     else contacts.get((tick, b["role"], b["channel"], b["bone"])))
            if nodes[tick] != b["node"] or value is None:
                raise ValueError(f"missing observation at tick {tick} for {b}")
            samples.append(value)
        peak = max(samples)
        results.append(dict(b, observed_mm=peak, samples=len(samples), worst_tick=first + samples.index(peak),
                            breached=peak > b["max_mm"]))
    builds = [pair["initiator_build"], pair["target_build"]] + ["preset_average"] * (len(roles) - 2)
    return dict(role_tuple=list(zip(roles, builds)), bands=results,
                first_tick=min(nodes), last_tick=max(nodes))


def summarize(groups, packs):
    expected = set(product(packs, RATES, MODES))
    directions = {}
    for g in groups:
        observed = set()
        for case in g["cases"]:
            roles = tuple(map(tuple, case["candidate"]["evidence"]["role_tuple"]))
            direction = (case["scene_id"], roles)
            if (not roles or direction in observed or len(dict(roles)) != len(roles)
                    or roles[0][1] != case["initiator_build"]
                    or (roles[1][1] if len(roles) > 1 else "(solo)") != case["target_build"]):
                raise ValueError(f"invalid ordered role tuple {direction}")
            observed.add(direction)
        if not observed or directions.setdefault(g["pack_id"], observed) != observed:
            raise ValueError("ordered role coverage changed across clocks or variants")
        key = g["pack_id"], g["fps"], g["mode"]
        if key not in expected:
            raise ValueError(f"unexpected or duplicate group {key}")
        expected.remove(key)
    if expected:
        raise ValueError(f"missing signoff groups {sorted(expected)}")
    bands = [b for g in groups for c in g["cases"] for b in c["candidate"]["evidence"]["bands"]]
    return {status: dict(evaluated=len(rows), breaches=sum(b["breached"] for b in rows))
            for status in ("approved", "proposed")
            for rows in [[b for b in bands if b["status"] == status]]}


def markdown(report):
    lines = ["# Offline contact signoff", "", f"Comparison status **{report['status']}**", ""]
    if "error" in report:
        lines.append(report["error"])
    for status, counts in report.get("signoff", {}).items():
        lines.append(f"- {status} bands exceeded in {counts['breaches']} of {counts['evaluated']} evaluations")
    if "surface_budgets" in report:
        b = report["surface_budgets"]
        lines.append(f"- {b['status']} surface budgets recorded (clearance >= {b['non_contact_min_clearance_mm']} mm, "
                     f"{b['cpu_ms_per_scene_p95']} ms p95); not evaluated until surface measurement exists")
    lines.extend(["", "| Pack | Hz | Variant | Cases | Failing | Regressions | Coverage changes |",
                  "|---|---:|---|---:|---:|---:|---:|"])
    for g in report["groups"]:
        s = g["summary"]
        lines.append(f"| {g['pack_id']} | {g['fps']} | {g['mode']} | {s['total']} | "
                     f"{s['candidate']['failing']} | {s['regression_cases']} | {s['coverage_changes']} |")
    return "\n".join(lines) + "\n"
