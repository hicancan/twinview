#!/usr/bin/env python3
"""Independently measure fixed-camera native diagnostic receipts."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import numpy as np
from PIL import Image


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def verify(path, receipt):
    with path.open("rb") as data:
        actual = {"sha256": hashlib.file_digest(data, "sha256").hexdigest(),
                  "bytes": path.stat().st_size}
    if actual != receipt:
        raise ValueError(f"file receipt mismatch: {path}")


def picture(path):
    with Image.open(path) as im:
        return np.asarray(im.convert("RGB"))


def compare(root, metrics):
    receipt = read(root / "pair-receipt.json")
    base = receipt["pairs"]["baseline"]
    cand = receipt["pairs"]["candidate"]
    assert set(base["captures"]) == set(cand["captures"]) and base["captures"]
    output = {"method":"diagnostic only; no device signoff", "views": {}}
    for name, b in base["captures"].items():
        c = cand["captures"][name]
        assert b["time"] == c["time"] and b["camera"] == c["camera"], name
        assert b["render"]["adapter"] == c["render"]["adapter"], name
        camera = next((path for path in sorted(root.glob("*.json"), key=lambda p: -len(p.stem))
                       if name.startswith(path.stem + "-")), None)
        if camera is None:
            raise ValueError(f"missing fixed camera for {name}")
        verify(camera, b["camera"])
        camera_data = read(camera)
        files = [root / role / f"{name}.png" for role in ("baseline", "candidate")]
        for file, setting in zip(files, (b, c), strict=True):
            verify(file, setting["image"])
        first, second = map(picture, files)
        assert first.shape == second.shape == (camera_data["height"], camera_data["width"],3)
        d = np.abs(first.astype(np.int16) - second.astype(np.int16))
        row = {"camera_sha256":b["camera"]["sha256"],"instant":b["time"],
               "backend":b["render"]["adapter"],"changed_pixel_fraction":float(np.any(d,axis=2).mean()),
               "channels_mean_abs_delta":float(d.mean()),"max_channel_delta":int(d.max()),
               "peak_rss_kib":[b["peak_rss_kib"], c["peak_rss_kib"]],
               "first_scene_bytes":[b["render"]["first_frame_scene_bytes"], c["render"]["first_frame_scene_bytes"]]}
        # New custom or high views record alpha/color diagnostics but are
        # never measured using rectangles calibrated for another camera.
        spec = metrics.SETUP
        view = next((key for key in spec["views"] if name.startswith(key + "-")), None)
        if view and camera_data == spec["views"][view]["camera"] | {
            "width":spec["width"], "height":spec["height"]
        }:
            old, new = (metrics.measure(p,spec["views"][view]["regions"],scale=spec["roi_scale"])
                        for p in files)
            g=spec["gates"]
            row["locked_baseline"]={"wall_ground":metrics.compare(old[0]["wall"],old[0]["ground"],g["wall_delta_255"]),
                                    "road_grass":metrics.compare(old[0]["road"],old[0]["grass"],g["road_delta_255"])}
            row["locked_candidate"]={"wall_ground":metrics.compare(new[0]["wall"],new[0]["ground"],g["wall_delta_255"]),
                                     "road_grass":metrics.compare(new[0]["road"],new[0]["grass"],g["road_delta_255"])}
            if name.endswith("-late"):
                row["locked_candidate"]["night_road_y255"] = new[0]["road"]["display_y_255"]
                row["locked_candidate"]["night_frame_y255"] = new[1]["display_y_255"]
                row["locked_candidate"]["night_road_pass"] = new[0]["road"]["display_y_255"] >= g["night_road_255"]
                row["locked_candidate"]["night_frame_pass"] = new[1]["display_y_255"] >= g["night_median_255"]
        output["views"][name] = row
    output["pack_wire_bytes"] = [base["pack"]["bytes"],cand["pack"]["bytes"]]
    output["renderer_sha256"] = [base["renderer"]["sha256"],cand["renderer"]["sha256"]]
    if "orbit" in base and "orbit" in cand:
        rb, rc = (x["orbit"]["render"] for x in (base,cand))
        assert all(rb[key] == rc[key] for key in ("width","height","backend","time","frame_completion"))
        for k in ("p95_frame_ms","mean_frame_ms","first_frame_ms","draw_calls_per_frame"):
            output.setdefault("orbit",{})[k]=[rb[k],rc[k]]
        output["orbit"]["comparison_warning"]="one sample per arm, not a 3-repeat regression gate"
    return output


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("root",type=Path)
    p.add_argument("--metrics",type=Path,required=True)
    a=p.parse_args()
    spec=importlib.util.spec_from_file_location("legacy_visual_metrics",a.metrics)
    m=importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
    print(json.dumps(compare(a.root,m),indent=2,ensure_ascii=False))
