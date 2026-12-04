import tempfile
import unittest
from argparse import Namespace
from pathlib import Path

from PIL import Image

from verify_xianlin import compare, distance, geometry, LOCK, METRICS
import json


class IndependentReviewTests(unittest.TestCase):
    def test_residuals_keep_inference_out_of_scoring(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "pairs.csv"
            path.write_text(
                "id,scope,source_id,source_lng,source_lat,actual_lng,actual_lat\n"
                "mapped,mapped,point/a,118.9,32.1,118.9,32.1\n"
                "ref,reference,fixture/b,118.9,32.1,118.9,32.10001\n"
                "guess,inferred,,,,118.9,32.1\n"
            )
            r = geometry(Namespace(points=path))["by_scope"]
            self.assertEqual(r["mapped"]["rms_m"], 0)
            self.assertAlmostEqual(r["reference"]["rms_m"], 1.112, places=3)
            self.assertEqual(r["inferred"]["count"], 1)
            self.assertIsNone(r["inferred"]["rms_m"])
            self.assertTrue(distance((118.9, 32.1), (118.91, 32.1)) < 1000)

    def test_comparison_requires_matching_conditions_and_repeated_metrics(self):
        with tempfile.TemporaryDirectory() as directory:
            temp = Path(directory)
            Image.new("RGB", (2, 3)).save(temp / "frame.png")
            sample = dict.fromkeys(LOCK, "same") | {
                "resolution": [2, 3], "renderer_revision": "abc", "scene_revision": "abc",
                "pack_sha256": "example", "screenshot": "frame.png",
            }
            samples = [dict.fromkeys(METRICS, i) for i in (10, 12, 14)]
            base, cand = temp / "base.json", temp / "cand.json"
            base.write_text(json.dumps(sample | {"runs": samples}))
            cand.write_text(json.dumps(sample | {"runs": samples}))
            args = Namespace(baseline=base, candidate=cand, **{"max_" + k + "_pct": 0 for k in METRICS})
            self.assertTrue(compare(args)["timing_budgets_pass"])
            args.max_full_wire_bytes_pct = None
            self.assertFalse(compare(args)["timing_budgets_pass"])
            cand.write_text(json.dumps(sample | {"runs": samples[:1]}))
            with self.assertRaisesRegex(ValueError, "at least three"):
                compare(args)
            cand.write_text(json.dumps(sample | {"device": "other", "runs": samples}))
            with self.assertRaisesRegex(ValueError, "device"):
                compare(args)


if __name__ == "__main__":
    unittest.main()
