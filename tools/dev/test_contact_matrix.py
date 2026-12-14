import copy
import unittest

from contact_matrix import METRICS, compare


class MatrixTests(unittest.TestCase):
    def setUp(self):
        pair = dict.fromkeys(METRICS, 1.0)
        pair.update(initiator_build="a", target_build="b", passed=False, ticks_simulated=30,
                    min_hand_to_entry_clearance_mm=None, hand_clearance_depth_clamped=False)
        self.before = dict(total_pairs=2, passed_pairs=0, failed_pairs=2, passed=False,
                           budgets={}, scenes=[dict(pack_id="pack", scene_id="scene",
                           pairs=[pair, dict(pair, initiator_build="c")])])
        self.after = copy.deepcopy(self.before)
        self.pairs = self.after["scenes"][0]["pairs"]

    def test_worsening_in_a_failing_pair_cannot_hide_behind_an_improvement(self):
        self.pairs[0]["max_foot_skate_mm_s"] = 0.5
        self.pairs[1]["max_foot_skate_mm_s"] = 1.5
        self.pairs.reverse()
        results = list(compare(self.before, self.after, 2))
        self.assertEqual(len(results), 1)
        self.assertIn("max_foot_skate_mm_s", results[0])

    def test_missing_duplicate_or_unmeasured(self):
        self.assertEqual(list(compare(self.before, self.after, 2)), [])
        self.pairs[0]["max_ik_error_mm"] = float("nan")
        self.assertEqual(len(list(compare(self.before, self.after, 2))), 1)
        self.pairs[0]["initiator_build"] = "c"
        with self.assertRaises(ValueError):
            list(compare(self.before, self.after, 2))
        self.pairs.pop()
        with self.assertRaises(ValueError):
            list(compare(self.before, self.after, 2))


if __name__ == "__main__":
    unittest.main()
