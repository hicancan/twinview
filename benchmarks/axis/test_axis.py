import json
import tempfile
import unittest
from pathlib import Path

import numpy as np

from report import key_values, pack_coverage, report, sha256, summarize, temporal
from route import authored_route, freeze


class AxisTests(unittest.TestCase):
    def test_temporal_distinguishes_one_way_detail_from_reversal(self):
        def rgb(value):
            return np.full((3, 4, 3), value, dtype=np.uint8)
        self.assertEqual(temporal([rgb(0), rgb(30), rgb(70)])["mean_reversal_score"], 0)
        flicker = temporal([rgb(0), rgb(70), rgb(0)])
        self.assertAlmostEqual(flicker["mean_reversal_score"], 70/255, places=6)
        self.assertEqual(flicker["max_changed_pixel_fraction"], 1)
        self.assertEqual(temporal([rgb(0), rgb(2), rgb(0)])["mean_reversal_score"], 0)
        with self.assertRaises(ValueError):
            temporal([rgb(0), rgb(5)])

    def test_summary_keeps_real_samples_and_omits_unsampled_vram(self):
        sample = {"frames": [{"phase": "walk", "frame_ms": n, "geometry_bytes": n*3} for n in (11, 33, 22)]}
        stats = summarize(sample)
        self.assertEqual(stats["p50_frame_ms"], 22)
        self.assertEqual(stats["p99_frame_ms"], 33)
        self.assertEqual(stats["peak_geometry_bytes"], 99)
        self.assertIsNone(stats["peak_render_target_bytes"])

    def test_route_is_connected_and_snaps_gate_to_an_authored_segment(self):
        gate = [118.92627, 32.10846]
        south = [118.92620, 32.10829]
        junction = [118.92620, 32.11077]
        axis = [118.926405, 32.11121]
        door = [118.92677, 32.11352]
        def f(feature_id, coords, kind='Point', **extra):
            return {"type": "Feature", "properties": {"id": feature_id, **extra},
                    "geometry": {"type": kind, "coordinates": coords}}
        layers = {
            "places": [f("仙林/南门", gate)],
            "entrances": [f("仙林/图书馆/entrance/02", door)],
            "ways": [f("route", [south, junction, axis, door], "LineString",
                       name="鼎新大道")],
        }
        layers["ways"][0]["properties"]["kind"] = "pedestrian"
        r = authored_route(layers)
        self.assertLess(r["anchors"]["gate"]["snap_m"], 12)
        self.assertEqual(r["points"][r["axis_index"]], tuple(axis))
        self.assertEqual(r["points"][-1], tuple(door))
        self.assertEqual(r["segment_way_ids"], ["route"] * 3)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"map"/"layers").mkdir(parents=True)
            for k, features in layers.items():
                (root/"map"/"layers"/f"{k}.geojson").write_text(json.dumps({"features": features}))
            self.assertEqual(freeze(root, "sha")["map_revision"], "sha")
            self.assertEqual(set(freeze(root, "sha")["source_sha256"]), set(layers))

    def test_different_ranges_can_repeat_pack_bytes(self):
        spans = [{"path":"/data/twin.pack","status":206,"range":f"bytes={a}-{b}","bytes":b-a+1}
                 for a,b in [(3,7),(0,4),(0,4)]]
        result = pack_coverage({"requests":spans})
        self.assertEqual(result, {"completed_responses":3,"pack_body_bytes":15,
                                  "distinct_offset_bytes":8,"repeat_offset_bytes":7})

    def test_pack_coverage_counts_only_complete_ranges(self):
        self.assertIsNone(pack_coverage(None))
        other = {"path": "/data/twin.json", "status": 200, "bytes": 9}
        self.assertEqual(pack_coverage({"requests": [other]})["pack_body_bytes"], 0)
        for status, span, size in ((200, None, 9), (206, "bytes=7-6", 0), (206, "bytes=0-9", 9)):
            request = {"path": "/data/twin.pack", "range": span, "status": status, "bytes": size}
            with self.subTest(request=request), self.assertRaises(ValueError):
                pack_coverage({"requests": [request]})

    def test_mismatched_pack_cannot_create_a_comparison_sheet(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = [root/"base", root/"next"]
            for i,p in enumerate(paths):
                p.mkdir()
                (p/"poses.json").write_text("{}")
                (p/"capture.json").write_text(json.dumps({
                    "poses_sha256":sha256(p/"poses.json"), "manifest_sha256":"manifest",
                    "pack_sha256":"pack" if i==0 else "changed", "route_sha256":"route",
                    "renderer_revision":"a"*40,
                }))
            with self.assertRaisesRegex(ValueError, "incomparable capture.*pack_sha256"):
                report(list(zip(("base","next"),paths)),root,
                       {"manifest_sha256":"manifest","pack_sha256":"pack","route_sha256":"route"})
            self.assertFalse((root/"contact-sheet.png").exists())

    def test_labels_cannot_escape_output(self):
        for value in ("../path=x", "..=x", "a\\b=x", "x"):
            with self.assertRaises(ValueError):
                key_values([value])


if __name__ == "__main__":
    unittest.main()
