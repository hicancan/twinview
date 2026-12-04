#!/usr/bin/env python3
"""Inventory map truth and compare separately captured like-for-like render receipts."""
import argparse
import csv
import hashlib
import json
import math
import statistics
import subprocess
from pathlib import Path


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def geo(path):
    return read(path)["features"]


def identity(rows, identifier):
    found = [r for r in rows if r["properties"].get("id") == identifier]
    if len(found) != 1:
        raise ValueError(f"expected 1 record for {identifier}, got {len(found)}")
    return found[0]


def coord(point):
    lng, lat = (float(x) for x in point)
    if not (-180 <= lng <= 180 and -90 <= lat <= 90):
        raise ValueError(f"invalid WGS84 point {point!r}")
    return lng, lat


def distance(a, b):
    x1, y1 = map(math.radians, coord(a))
    x2, y2 = map(math.radians, coord(b))
    arc = math.sin((y2-y1)/2)**2 + math.cos(y1)*math.cos(y2)*math.sin((x2-x1)/2)**2
    return 2 * 6_371_008.8 * math.asin(math.sqrt(min(1, arc)))


def source(args):
    map_root, view_root = args.map_repo, args.twinview
    layers = map_root / "map/layers"
    landscape = map_root / "twin/landscape"
    gate = identity(geo(layers / "places.geojson"), "仙林/南门")
    library = identity(geo(layers / "entrances.geojson"), "仙林/图书馆/entrance/03")
    terrain = geo(layers / "terrain.geojson")
    datum, = (x for x in terrain if x["properties"].get("kind") == "datum")
    ways = [x for x in geo(layers / "ways.geojson")
            if x["properties"].get("name") == "鼎新大道"
            and x["properties"].get("id", "").startswith("仙林/")]
    files = (layers / "places.geojson", layers / "entrances.geojson", layers / "ways.geojson",
             layers / "terrain.geojson", landscape / "trees.geojson", landscape / "planting.json",
             landscape / "ground-life.json", landscape / "site-furniture.json",
             map_root / "bindings/terrain/source.json", map_root / "LICENSES.md")
    night = view_root / "benchmarks/night/views.json"
    cams = {v: data["camera"] for v, data in read(night)["views"].items()}
    assert {"gate", "library"}.issubset(cams)
    return {
        "method": "Static source inventory, not a render or independent field survey.",
        "map_revision": subprocess.check_output(["git", "-C", map_root, "rev-parse", "HEAD"], text=True).strip(),
        "twinview_revision": subprocess.check_output(["git", "-C", view_root, "rev-parse", "HEAD"], text=True).strip(),
        "sources_sha256": {p.relative_to(map_root).as_posix(): sha(p) for p in files},
        "frozen_night_views_sha256": sha(night),
        "south_gate_wgs84": gate["geometry"]["coordinates"],
        "library_west_entrance_wgs84": library["geometry"]["coordinates"],
        "gate_to_library_straight_line_m": round(distance(
            gate["geometry"]["coordinates"], library["geometry"]["coordinates"]), 3),
        "dingxin_way_features": len(ways),
        "dingxin_way_kind_counts": {k: sum(x["properties"].get("kind") == k for x in ways)
                                   for k in sorted({x["properties"]["kind"] for x in ways})},
        "explicit_tree_points": len(geo(landscape / "trees.geojson")),
        "procedural_lamp_rules": len(read(landscape / "ground-life.json")["lamps"]),
        "terrain_control_count_including_water_and_datum": len(terrain),
        "terrain_zero_point_wgs84": datum["geometry"]["coordinates"],
        "terrain_zero_egm2008_m": datum["properties"]["height_m"],
    }


def geometry(args):
    """Residuals only where an independently identified control was measured."""
    groups = {"mapped": [], "reference": [], "inferred": [], "unknown": []}
    seen = set()
    with args.points.open(encoding="utf-8-sig", newline="") as stream:
        for row in csv.DictReader(stream):
            item, scope = row["id"], row["scope"]
            if item in seen or scope not in groups:
                raise ValueError(f"duplicate or invalid geometry pair: {row!r}")
            seen.add(item)
            published = coord((row["actual_lng"], row["actual_lat"]))
            if scope in ("mapped", "reference"):
                if not row["source_id"].strip():
                    raise ValueError(f"missing reference identity: {item}")
                expected = coord((row["source_lng"], row["source_lat"]))
                groups[scope].append((item, distance(published, expected)))
            else:
                groups[scope].append((item, None))
    def stats(rows):
        residuals = sorted(x[1] for x in rows if x[1] is not None)
        return {"count": len(rows), "sample_m": residuals, "rms_m":
                math.sqrt(sum(x*x for x in residuals)/len(residuals)) if residuals else None,
                "p95_m": residuals[math.ceil(.95*len(residuals))-1] if residuals else None,
                "max_m": max(residuals) if residuals else None}
    return {"by_scope": {scope: stats(rows) for scope, rows in groups.items()},
            "note": "Mapped checks source fidelity only; reference checks require a separately identified control. Missing controls do not score zero."}


LOCK = ("platform", "device", "driver", "backend", "resolution", "pose_sha256",
        "time", "grade", "state", "timing_definition", "memory_definition", "cache", "run_seconds")
METRICS = ("p95_frame_ms", "peak_memory_bytes", "first_frame_body_bytes", "full_wire_bytes")


def finitepositive(val):
    return isinstance(val, (int, float)) and not isinstance(val, bool) and math.isfinite(val) and val > 0


def compare(args):
    base, cand = read(args.baseline), read(args.candidate)
    if not all(k in base and k in cand and base[k] == cand[k] and base[k] not in (None, "", [])
               for k in LOCK):
        bad = [k for k in LOCK if k not in base or k not in cand or base[k] != cand[k]
               or base[k] in (None, "", [])]
        raise ValueError("incomparable receipt: missing or mismatched " + ", ".join(bad))
    from PIL import Image
    hashes = []
    for receipt, receipt_path in ((base, args.baseline), (cand, args.candidate)):
        if type(receipt.get("runs")) is not list or len(receipt["runs"]) < 3:
            raise ValueError(f"at least three jobs per comparison arm: {receipt_path}")
        for run in receipt["runs"]:
            if not all(finitepositive(run.get(k)) for k in METRICS):
                raise ValueError(f"missing metric or invalid sample: {run!r}")
        for key in ("renderer_revision", "scene_revision", "pack_sha256", "screenshot"):
            if not isinstance(receipt.get(key), str) or not receipt[key]:
                raise ValueError(f"missing {key}: {receipt_path}")
        screenshot = receipt_path.parent / receipt["screenshot"]
        with Image.open(screenshot) as im:
            if list(im.size) != receipt["resolution"]:
                raise ValueError(f"screenshot size does not match receipt: {screenshot}")
        hashes.append(sha(screenshot))
    limits = {k: getattr(args, "max_" + k + "_pct") for k in METRICS}
    metrics = {}
    for k in METRICS:
        old, new = (statistics.median(r[k] for r in x["runs"]) for x in (base, cand))
        pct = 100*(new - old)/old
        bound = limits[k]
        metrics[k] = {"baseline_median": old, "candidate_median": new, "delta_pct": pct,
                      "budget_delta_pct": bound, "pass": pct <= bound if bound is not None else None}
    timed_pass = all(m["pass"] is True for m in metrics.values())
    return {"locked": {k: base[k] for k in LOCK}, "screenshots_sha256": hashes,
            "measured": metrics, "timing_budgets_pass": timed_pass,
            "note": "No overall signoff from metrics: inspect fixed view and verify geometry and license independently."}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    subs = p.add_subparsers(dest="action", required=True)
    a = subs.add_parser("source")
    a.add_argument("--map-repo", type=Path, required=True)
    a.add_argument("--twinview", type=Path, required=True)
    b = subs.add_parser("geometry")
    b.add_argument("points", type=Path)
    c = subs.add_parser("compare")
    c.add_argument("baseline", type=Path)
    c.add_argument("candidate", type=Path)
    for k in METRICS:
        c.add_argument("--max-" + k.replace("_", "-") + "-pct", type=float)
    args = p.parse_args()
    result = {"source": source, "geometry": geometry, "compare": compare}[args.action](args)
    print(json.dumps(result, indent=2, ensure_ascii=False, allow_nan=False))


if __name__ == "__main__":
    main()
