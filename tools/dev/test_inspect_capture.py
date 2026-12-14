from inspect_capture import inspect


def test_observations():
    scope = dict(session_id="qa", scene_id=1, target_raw=2, target_generation=1)
    geometry = dict(player_raw=3, player_generation=1, prop_raw=4, attachment_seq=1)
    sample = dict(**scope, **geometry, tick=5, pose_tick=5, obstacle_scan_tick=5,
                  coverage_complete=True, ok=True, prop_tip_to_mouth_error_mm=4.,
                  observation=dict(tick=5, pose=dict(query=dict(tick=5)),
                                   solver_contact=dict(tick=5, radial_offset_m=[0.003, 0.004]),
                                   arm=dict(tick=5, wrist_clamped=True)))
    report = dict(**scope, geometry=geometry, probe_samples=[sample, dict(sample, target_generation=2)])
    row, stale = inspect(report)
    assert row["solver_radial_mm"] == 5.0 and row["observed_error_mm"] == 4.
    assert row["wrist_clamped"] and row["swing_excess_deg"] is None
    assert stale["discontinuous"] and stale["state"] == "stale" and stale["observed_error_mm"] is None
    sample["observation"]["arm"]["diagnostic"] = dict(swing_excess_deg=1.0, twist_excess_deg=0.)
    assert next(inspect(report))["swing_excess_deg"] == 1.
    sample["observation"]["arm"] = None
    assert next(inspect(report))["state"] == "missing"


if __name__ == "__main__":
    test_observations()
