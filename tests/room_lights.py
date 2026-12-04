import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
from room_lights import compile_schedule, strict_object  # noqa: E402


class RoomLights(unittest.TestCase):
    A = "仙林/教甲-101"
    B = "仙林/教甲-201"
    C = "仙林/教甲-301"
    D = "三牌楼/教乙-102"

    @classmethod
    def index(cls):
        return {
            "periods": [
                {"period": 1, "start": "19:00", "end": "19:45"},
                {"period": 2, "start": "19:55", "end": "20:40"},
                {"period": 3, "start": "23:30", "end": "00:20"},
            ],
            "rooms": [
                {"id": cls.A, "campus": "仙林", "listed": True},
                {"id": cls.B, "campus": "仙林", "listed": True},
                {"id": cls.C, "campus": "仙林", "listed": True},
                {"id": cls.D, "campus": "三牌楼", "listed": True},
            ],
        }

    def test_join_time_privacy_and_missing_days(self):
        def occupant(first, last):
            return {"periods": [first, last], "teachers": ["NO_TEACHER"],
                    "classes": ["NO_STUDENT_CLASS"], "course": "NO_COURSE"}

        sample = [
            {"date": "2026-12-05", "free": {}, "occupied": {}},
            {"date": "2026-12-03", "occupied": {
                self.A: [occupant(1, 2), occupant(2, 2), occupant(3, 3)],
                self.D: [occupant(1, 2)], self.C: [occupant(1, 2)],
            }},
        ]
        result, stats = compile_schedule(self.index(), {"rooms": [self.D, self.B, self.A]}, sample)
        self.assertEqual(result["rooms"], [self.A, self.B])
        self.assertEqual(result["days"], {
            "2026-12-03": {"occupied": {self.A: [[1140, 1240], [1410, 1460]]}},
            "2026-12-05": {"occupied": {}},
        })
        self.assertEqual(stats["published_rooms_not_in_scene"], 1)
        self.assertEqual(stats["merged_intervals"], 2)
        self.assertNotIn("NO_", json.dumps(result))
        self.assertEqual(compile_schedule(self.index(), {"rooms": [self.A, self.B, self.D]}, reversed(sample))[0], result)

    def test_fails_closed_for_unknown_period_missing_occupied_or_duplicate_date(self):
        def derive(rows):
            return compile_schedule(self.index(), {"rooms": [self.A]}, rows)
        with self.assertRaises(ValueError):
            derive([{"date": "2026-12-03", "occupied": {self.A: [{"periods": [1, 100]}]}}])
        with self.assertRaises(KeyError):
            derive([{"date": "2026-12-03", "free": {}}])
        with self.assertRaises(ValueError):
            derive([{"date": "2026-12-03", "occupied": {}}] * 2)
        with self.assertRaises(ValueError):
            json.loads('{"occupied":{},"occupied":{}}', object_pairs_hook=strict_object)

    def test_cli_output_and_hash_receipt_are_repeatable(self):
        import subprocess
        script = Path(__file__).resolve().parents[1] / "tools" / "room_lights.py"
        with tempfile.TemporaryDirectory() as temp:
            temp = Path(temp)
            for path, data in [
                ("index.json", self.index()),
                ("manifest.json", {"rooms": [self.B, self.A]}),
                ("2026-12-03.json", {"date": "2026-12-03", "occupied": {}}),
            ]:
                (temp / path).write_text(json.dumps(data), encoding="utf-8")
            snapshots = []
            for _ in range(2):
                subprocess.run([sys.executable, str(script), "--index", "index.json",
                                "--manifest", "manifest.json", "--day", "2026-12-03.json",
                                "--out", "out.json", "--report", "report.json"],
                               cwd=temp, check=True)
                snapshots.append(tuple((temp / path).read_bytes() for path in ("out.json", "report.json")))
            self.assertEqual(*snapshots)
            self.assertEqual(json.loads(snapshots[0][1])["matched_canonical_room_ids"], 2)


if __name__ == "__main__":
    unittest.main()
