"""Collect matched-camera replay evidence without charging screenshot readback to timing."""
import argparse
from collections import Counter
import os
import re
import shutil
import hashlib
import json
import platform
import subprocess
import time
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

LANDMARKS = ("gate", "axis", "library", "500m")


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run_measured(command, output, env=None):
    import psutil
    peak_rss = 0
    observations = 0
    with output.open("wb") as log, subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT, env=env) as process:
        p = psutil.Process(process.pid)
        while process.poll() is None:
            live = []
            try:
                live = [p, *p.children(recursive=True)]
            except psutil.Error:
                pass
            rss = 0
            for child in live:
                try:
                    m = child.memory_info()
                    # Sample summed RSS for a process family. Never add distinct
                    # individual high water marks measured at different instants.
                    rss += m.rss
                except psutil.Error:
                    pass
            peak_rss = max(peak_rss, rss)
            observations += 1
            time.sleep(0.02)
        if process.returncode:
            raise RuntimeError(f"replay exited {process.returncode}; see {output}")
    return {"sampled_peak_rss_bytes": peak_rss if observations else None,
            "rss_sample_interval_target_ms": 20, "memory_samples": observations,
            "rss_scope": "sum of live replay process-family RSS; shared pages may be counted twice; not VRAM"}


def luma(rgb):
    return rgb.astype(np.float32) @ np.array([0.2126, 0.7152, 0.0722], dtype=np.float32)


def pixels(path):
    with Image.open(path) as im:
        return np.asarray(im.convert("RGB"))


def temporal(images, threshold=3.):
    """Signed A->B->A luma reversals at the same pixel and at the same camera."""
    frames = iter(images)
    prev = luma(next(frames))
    last_delta = None
    alternating, jumps = [], []
    for frame in frames:
        curr = luma(frame)
        delta = curr - prev
        one_way = np.abs(delta)
        jumps.append(float(np.mean(one_way > threshold)))
        if last_delta is not None:
            mask = ((np.signbit(last_delta) != np.signbit(delta))
                    & (np.abs(last_delta) > threshold) & (one_way > threshold))
            alternating.append(float(np.mean(np.where(mask,
                                             np.minimum(np.abs(last_delta), one_way), 0)) / 255))
        prev, last_delta = curr, delta
    if not alternating:
        raise ValueError("at least three same-pose screenshots needed")
    return {"frames": len(jumps) + 1, "threshold_srgb_code_values": threshold,
            "mean_reversal_score": float(np.mean(alternating)), "max_reversal_score": max(alternating),
            "mean_changed_pixel_fraction": float(np.mean(jumps)), "max_changed_pixel_fraction": max(jumps),
            "reversal_score_per_triplet": alternating, "changed_pixel_fraction_per_pair": jumps}


def contact_sheet(cases, output):
    w, h = 400, 225
    sheet = Image.new("RGB", (4*w, len(cases)*(h+27)+23), "#18202a")
    draw = ImageDraw.Draw(sheet)
    for i, (label, folder) in enumerate(cases):
        for j, view in enumerate(LANDMARKS):
            with Image.open(folder / f"{view}.png") as image:
                thumb = image.convert("RGB")
                thumb.thumbnail((w, h), Image.Resampling.LANCZOS)
                sheet.paste(thumb, (j*w + (w-thumb.width)//2, i*(h+27) + (h-thumb.height)//2))
            draw.text((j*w+8, i*(h+27)+h+6), f"{label} | {view}", fill="#ffffff")
    draw.text((8, len(cases)*(h+27)+3), "Source: hicancan/njupt-map; © OpenStreetMap contributors (ODbL)", fill="#ffffff")
    sheet.save(output)


def compare_images(ref, candidate):
    a, b = pixels(ref), pixels(candidate)
    if a.shape != b.shape:
        raise ValueError("same-pose comparison requires same image extent")
    diff = np.abs(a.astype(np.int16) - b.astype(np.int16))
    return {"mae_srgb_codes": float(diff.mean()),
            "pixel_fraction_changed_above_3": float(np.mean(np.max(diff, axis=2) > 3))}


def pack_coverage(download):
    """Separate repeated range bodies from unique compressed pack offsets."""
    if download is None:
        return None
    spans = []
    for row in download["requests"]:
        if row["path"] != "/data/twin.pack":
            continue
        m = re.fullmatch(r"bytes=(\d+)-(\d+)", row["range"] or "")
        if row["status"] != 206 or not m:
            raise ValueError("benchmark pack transfer must be an exact range")
        a, last = map(int, m.groups())
        b = last + 1
        if a >= b or b - a != row["bytes"]:
            raise ValueError("HTTP body length does not match the pack range")
        spans.append((a, b))
    total = sum(b - a for a, b in spans)
    distinct = 0
    end = 0
    for a, b in sorted(spans):
        distinct += max(0, b - max(a, end))
        end = max(end, b)
    return {"completed_responses": len(spans), "pack_body_bytes": total,
            "distinct_offset_bytes": distinct, "repeat_offset_bytes": total - distinct}


def summarize(timing):
    frames = timing["frames"]
    intervals = [f for f in frames if f["frame_ms"] is not None]
    cutoffs = np.percentile([f["frame_ms"] for f in intervals], [50, 95, 99], method="higher").tolist()
    per_phase = {}
    for phase in dict.fromkeys(f["phase"] for f in frames):
        group = [f["frame_ms"] for f in intervals if f["phase"] == phase]
        if not group:
            continue
        per_phase[phase] = {"count": len(group), "p95_frame_ms": float(np.percentile(group, 95, method="higher"))}
    resident = [f["residency"] for f in frames if f.get("residency") is not None]
    rasters = Counter("x".join(map(str,f["render_size"])) for f in frames if f.get("render_size"))
    geometry = [f["geometry_bytes"] for f in frames if f.get("geometry_bytes") is not None]
    targets = [f["render_target_bytes"] for f in frames if f.get("render_target_bytes") is not None]
    return {"frames": len(frames), "intervals": len(intervals), "p50_frame_ms": cutoffs[0], "p95_frame_ms": cutoffs[1],
            "p99_frame_ms": cutoffs[2], "phase": per_phase, "render_size_frame_counts":dict(rasters),
            "peak_geometry_bytes": max(geometry,default=None),
            "peak_render_target_bytes": max(targets,default=None),
            "peak_detail_cpu_bytes": max((r["cpuBytes"] for r in resident),default=None),
            "peak_detail_gpu_bytes": max((r["gpuBytes"] for r in resident),default=None),
            "observed_detail_evictions": max((r["evictions"] for r in resident),default=None),
            "observed_detail_rejections": max((r["rejected"] for r in resident),default=None)}


def report(cases, out, provenance):
    result = {"format": "twinview-axis-report/1", "provenance": provenance, "replays": {}}
    ref = cases[0][1]
    pose_reference = json.loads((ref/"poses.json").read_text(encoding="utf-8"))
    common = ("manifest_sha256", "pack_sha256", "route_sha256", "poses_sha256", "viewport",
              "device_pixel_ratio", "iso_time", "frozen_animation_seconds", "mechanism",
              "backend", "adapter", "browser", "chrome_flags")
    reference = read_json(ref/"capture.json")
    for label, folder in cases:
        capture = read_json(folder/"capture.json")
        for key in common:
            if capture.get(key) != reference.get(key):
                raise ValueError(f"incomparable capture in {label}: {key}")
        for key in ("manifest_sha256", "pack_sha256", "route_sha256"):
            if capture.get(key) != provenance[key]:
                raise ValueError(f"capture {label} does not match requested input: {key}")
        if capture.get("poses_sha256") != sha256(folder/"poses.json"):
            raise ValueError(f"capture {label} has a changed pose file")
        if not re.fullmatch(r"[0-9a-f]{40}", capture.get("renderer_revision", "")):
            raise ValueError(f"capture {label} is missing exact renderer revision")
    for label, folder in cases:
        poses = folder/"poses.json"
        if json.loads(poses.read_text(encoding="utf-8")) != pose_reference:
            raise ValueError(f"unmatched pose, ground height or viewport in {label}")
        timing = read_json(folder/"timing.json")
        memory = folder/"memory.json"
        result["replays"][label] = {
            "poses_sha256": sha256(poses), "timing": summarize(timing),
            "backend": timing["adapter"], "download": timing.get("download"),
            "pack_range_coverage":pack_coverage(timing.get("download")),
            "capture": read_json(folder/"capture.json"),
            "scene_wire_bytes_read": timing.get("scene_wire_bytes_read"),
            "memory": read_json(memory) if memory.is_file() else None,
            "visual_comparison_vs_first": {k: compare_images(ref/f"{k}.png", folder/f"{k}.png")
                                           for k in LANDMARKS},
            "same_pose_temporal": {
                k: temporal(pixels(p) for p in sorted(folder.glob(f"{k}-probe-*.png")))
                for k in LANDMARKS},
        }
    def pct(old, new):
        return 100*(new/old-1) if old and new is not None else None
    baseline = result["replays"][cases[0][0]]
    result["change_vs_first_pct"] = {
        label: {**{p:pct(baseline["timing"][p], case["timing"][p])
                   for p in ("p50_frame_ms","p95_frame_ms","p99_frame_ms")},
                "scene_wire_bytes_read":pct(baseline["scene_wire_bytes_read"], case["scene_wire_bytes_read"]),
                "renderer_body_bytes":pct((baseline["download"] or {}).get("renderer_body_bytes"),
                                          (case["download"] or {}).get("renderer_body_bytes")),
                "completed_scene_body_bytes":pct((baseline["download"] or {}).get("scene_body_bytes"),
                                                 (case["download"] or {}).get("scene_body_bytes")),
                "sampled_peak_rss_bytes":pct((baseline["memory"] or {}).get("sampled_peak_rss_bytes"),
                                             (case["memory"] or {}).get("sampled_peak_rss_bytes"))}
        for label, case in result["replays"].items() if label != cases[0][0]
    }
    contact_sheet(cases, out/"contact-sheet.png")
    return result


def write_json(path, obj):
    path.write_text(json.dumps(obj, indent=2, ensure_ascii=False)+"\n", encoding="utf-8")


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def key_values(values):
    cases = []
    for value in values:
        if "=" not in value:
            raise ValueError("use label=/path")
        label, path = value.split("=", 1)
        if not label or "/" in label or "\\" in label or label in {".", ".."} or any(k == label for k, _ in cases):
            raise ValueError(f"invalid or duplicate label: {label}")
        cases.append((label, Path(path).resolve()))
    return cases


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--data", required=True, type=Path)
    p.add_argument("--route", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--native", action="append", default=[])
    p.add_argument("--browser", action="append", default=[], help="label=compiled site")
    p.add_argument("--chrome", type=Path)
    p.add_argument("--node", default=shutil.which("node"))
    p.add_argument("--poses", type=Path, help="generated poses.json for --browser cases")
    p.add_argument("--backend", choices=("webgpu","gl","auto"), default="webgpu")
    p.add_argument("--chrome-flag", action="append", default=[])
    p.add_argument("--fixed-raster", action="append", default=[], help="label(s) to disable adaptive raster")
    p.add_argument("--completed", action="append", default=[], help="label=folder from a separate capture")
    p.add_argument("--renderer-revision", action="append", default=[], help="full SHA for each input binary/site, label=sha")
    p.add_argument("--hz", type=int, default=12)
    p.add_argument("--width", type=int, default=960)
    p.add_argument("--height", type=int, default=540)
    a = p.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    manifest = a.data/"manifest.json"
    pack = a.data/read_json(manifest)["pack"]
    inputs = key_values(a.native)
    revisions = dict(s.split("=", 1) for s in a.renderer_revision)
    cases = key_values(a.completed)
    browser_inputs = key_values(a.browser)
    if browser_inputs and (not a.chrome or not a.poses or not a.node):
        p.error("--browser requires --chrome, --poses, and Node 22+")
    if browser_inputs and inputs:
        p.error("web and native clocks cannot be combined in one comparison")
    provenance = {
        "platform": platform.platform(),
        "manifest_sha256": sha256(manifest), "manifest_file_bytes": manifest.stat().st_size,
        "pack_sha256": sha256(pack), "pack_file_bytes": pack.stat().st_size, "route_sha256": sha256(a.route),
        "map_revision": read_json(a.route)["map_revision"], "binary_sha256": {},
        "sources": {"author_layers": "https://github.com/hicancan/njupt-map",
                    "openstreetmap": "© OpenStreetMap contributors (ODbL)",
                    "openstreetmap_license": "https://www.openstreetmap.org/copyright"},
        "renderer_revision": revisions,
    }
    for label, executable in inputs:
        case = a.out/label
        case.mkdir()
        if not re.fullmatch(r"[0-9a-f]{40}", revisions.get(label, "")):
            p.error(f"missing full --renderer-revision {label}=sha")
        provenance["binary_sha256"][label] = sha256(executable)
        options = [str(executable), "--data", str(a.data.resolve()), "--axis", str(a.route.resolve()),
                   "--height", str(a.height), "--width", str(a.width), "--axis-hz", str(a.hz),
                   "--time", "2026-06-21T12:00:00+08:00", "--out", str(case.resolve()), "--axis-pass"]
        memory = run_measured(options+["timing"], case/"timing.log")
        write_json(case/"memory.json", memory)
        with (case/"visuals.log").open("wb") as log:
            subprocess.run(options+["visuals"], stdout=log, stderr=subprocess.STDOUT, check=True)
        timing = read_json(case/"timing.json")
        write_json(case/"capture.json", {
            **{k:provenance[k] for k in ("manifest_sha256","pack_sha256","route_sha256")},
            "renderer_revision":revisions[label], "renderer_binary_sha256":provenance["binary_sha256"][label],
            "mechanism":"native-fenced", "backend":timing["adapter"], "adapter":timing["adapter"],
            "poses_sha256":sha256(case/"poses.json"),"viewport":timing["size"],"device_pixel_ratio":1,
            "iso_time":timing["iso_time"],"frozen_animation_seconds":timing["t_s"],
        })
        cases.append((label, case))
    for label, site in browser_inputs:
        case = a.out/label
        case.mkdir()
        if not re.fullmatch(r"[0-9a-f]{40}", revisions.get(label, "")):
            p.error(f"missing full --renderer-revision {label}=sha")
        options = [a.node, str(Path(__file__).with_name("browser.mjs")), str(a.chrome.resolve()),
                   str(a.data.resolve()), str(site), str(a.poses.resolve()), str(case.resolve()), a.backend,
                   "off" if label in a.fixed_raster else "on", *a.chrome_flag]
        env = os.environ | {"AXIS_ROUTE":str(a.route.resolve()),"AXIS_RUN_PASS":"timing",
                            "AXIS_RENDERER_REVISION":revisions[label]}
        memory = run_measured(options, case/"timing.log", env=env)
        write_json(case/"memory.json", memory)
        with (case/"visuals.log").open("wb") as log:
            subprocess.run(options, stdout=log, stderr=subprocess.STDOUT, check=True,
                           env=env | {"AXIS_RUN_PASS":"visuals"})
        cases.append((label, case))
    if not cases:
        p.error("provide --native, --browser, or --completed label=folder")
    if len({name for name, _ in cases}) != len(cases):
        p.error("case labels must be unique")
    write_json(a.out/"report.json", report(cases, a.out, provenance))


if __name__ == "__main__":
    main()
