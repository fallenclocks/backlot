"""Point stability in the moving frame of a rigid prop, independent of animation."""
import math


def number(value):
    # Recorded transforms originate as f32. Exclude booleans and JSON infinities.
    return type(value) in (float, int) and abs(value) <= 3.403e38


def vector(value, size=3):
    return isinstance(value, (list, tuple)) and len(value) == size and all(map(number, value))


def _cross(a, b):
    return (a[1]*b[2] - a[2]*b[1], a[2]*b[0] - a[0]*b[2], a[0]*b[1] - a[1]*b[0])


def socket_local_m(world_from_prop, socket_world_m):
    """Apply inverse rigid transform. Reject bad XYZW quaternions before normalizing."""
    position = world_from_prop.get("position")
    q = world_from_prop.get("rotation")
    if not (vector(socket_world_m) and vector(position) and vector(q, 4)):
        return None
    norm = math.hypot(*q)
    if abs(norm - 1.0) > 1e-3:
        return None
    v = [a - b for a, b in zip(socket_world_m, position)]
    xyz = [n / norm for n in q[:3]]
    cross = _cross(xyz, v)
    double = _cross(xyz, cross)
    return [x + 2 * (b - q[3] / norm * a) for x, a, b in zip(v, cross, double)]


def positive(value):
    return type(value) is int and value > 0


def obj(value):
    return value if isinstance(value, dict) else {}


def pose_sample(report, sample):
    """Check the native observation against its own report, capture plan and query."""
    geometry = obj(report.get("geometry"))
    capture = obj(report.get("capture"))
    plan = obj(capture.get("plan"))
    obs = obj(sample.get("observation"))
    pose = obj(obs.get("pose"))
    query = obj(pose.get("query"))
    tick = sample.get("tick")
    seq = sample.get("trace_seq")
    arm = obj(obs.get("arm"))
    solve = obj(obs.get("solver_contact"))
    rig = obj(obs.get("rig"))
    if not (positive(tick) and positive(seq) and pose and query and arm and solve and rig):
        return "missing", None, None
    if (capture.get("phase") != "after_commands" or geometry.get("frame") != "world_m"
            or report.get("evidence_version") != 2 or not plan):
        return "missing", None, None
    if (obs.get("failure") is not None or sample.get("coverage_complete") is not True
            or obs.get("coverage_complete") is not True or sample.get("ok") is not True):
        return "incomplete", None, None

    session = report.get("session_id")
    if (not isinstance(session, str) or not session.strip()
            or plan.get("session_id") != session or sample.get("session_id") != session
            or not plan.get("scenario") or report.get("scenario") != plan["scenario"]):
        return "stale", None, None
    for name, owner in (("scene_id", report), ("target_raw", report),
                        ("target_generation", report), ("player_raw", geometry),
                        ("player_generation", geometry), ("prop_raw", geometry),
                        ("attachment_seq", geometry)):
        if not positive(owner.get(name)) or not positive(sample.get(name)):
            return "missing", None, None
        if sample[name] != owner[name]:
            return "stale", None, None
    if len({sample["player_raw"], sample["target_raw"], sample["prop_raw"]}) != 3:
        return "invalid", None, None
    expected = [(sample, "pose_tick", tick), (sample, "obstacle_scan_tick", tick),
                (obs, "obstacle_scan_tick", tick), (obs, "trace_seq", seq),
                (pose, "attachment_seq", sample["attachment_seq"]),
                (pose, "prop_raw", sample["prop_raw"])]
    expected.extend((record, "tick", tick) for record in (obs, arm, solve, rig, query))
    for record in (plan, query):
        expected.append((record, "scene_id", sample["scene_id"]))
        for role in ("player", "target"):
            actor = obj(record.get(role))
            expected.append((actor, "raw", sample[role + "_raw"]))
            expected.append((actor, "gen", sample[role + "_generation"]))
    for record, name, identity in expected:
        if not positive(record.get(name)):
            return "missing", None, None
        if record[name] != identity:
            return "stale", None, None

    # Pin the first valid observed pair of bones and model. The native query is
    # per actor and attachment, not per arbitrary animation or clip label.
    binding = (pose.get("socket_bone"), query.get("target_bone"),
               query.get("model_hash"), query.get("prop_hash"))
    if not all(map(positive, binding)):
        return "missing", None, None
    point = socket_local_m(obj(pose.get("world_from_prop")), pose.get("socket_world_m"))
    if point is None or not vector(pose.get("target_world_m")):
        return "invalid", None, None
    return "measured", binding, point
