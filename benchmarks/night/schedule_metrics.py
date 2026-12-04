"""Measure scheduled and control window panes at identical camera and scene time."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

from metrics import measure


def sha256(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def run(command, log, error):
    with log.open("w", encoding="utf-8") as stdout, error.open("w", encoding="utf-8") as stderr:
        with subprocess.Popen(command, stdout=stdout, stderr=stderr) as child:
            peak = None
            if hasattr(os, "wait4"):
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
                peak = usage.ru_maxrss if os.uname().sysname == "Linux" else None
            if child.wait():
                raise RuntimeError(f"renderer failed: {error.read_text(encoding='utf-8')}")
    payload = json.loads(log.read_text(encoding="utf-8"))
    if peak is not None:
        payload["peak_rss_kib"] = peak
    return payload


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--pack", type=Path, required=True)
    p.add_argument("--render", type=Path, required=True)
    p.add_argument("--fixture", type=Path, required=True)
    p.add_argument("--schedule", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--bench-seconds", type=float, help="also run a fixed-camera bench at half image dimensions")
    p.add_argument("--assert-gate", action="store_true")
    a = p.parse_args()
    fixture = json.loads(a.fixture.read_text(encoding="utf-8"))
    if fixture["schedule_sha256"] != sha256(a.schedule):
        raise ValueError("fixture and supplied schedule are not the same snapshot")
    if fixture["payload_sha256"] != sha256(a.pack / "twin.pack"):
        raise ValueError("fixture and supplied geometry pack are not the same snapshot")
    a.out.mkdir(parents=True, exist_ok=True)
    camera = a.out / "camera.json"
    camera.write_text(json.dumps(fixture["camera"]) + "\n", encoding="utf-8")
    base = [str(a.render.resolve()), "--data", str(a.pack), "--time", fixture["instant"]]
    details = {"fixture": fixture, "binary_sha256": sha256(a.render), "visits": {}}
    for mode in ("control", "scheduled"):
        args = ["--room-light-schedule", str(a.schedule)] if mode == "scheduled" else []
        image = a.out / f"windows-{mode}.png"
        shot = run(base + ["--camera", str(camera), "--out", str(image)] + args,
                   a.out / f"render-{mode}.json", a.out / f"render-{mode}.log")
        pixel, _ = measure(image, fixture["regions"], whole=False)
        visit = details["visits"][mode] = {"screenshot_sha256": sha256(image), "regions": pixel, "frame": shot}
        if a.bench_seconds is not None:
            cam = {**fixture["camera"], "width": fixture["camera"]["width"] // 2,
                   "height": fixture["camera"]["height"] // 2}
            perf_cam = a.out / "camera-performance.json"
            perf_cam.write_text(json.dumps(cam) + "\n", encoding="utf-8")
            visit["perf"] = run(base + ["--camera", str(perf_cam), "--bench", "--bench-seconds", str(a.bench_seconds)] + args,
                                a.out / f"perf-{mode}.json", a.out / f"perf-{mode}.log")
    on = details["visits"]["scheduled"]["regions"]
    off = details["visits"]["control"]["regions"]
    lum = lambda region: region["relative_y"] + .05
    details["lit_vs_neighbor_ratio"] = lum(on["selected"]) / lum(on["neighbor"])
    details["same_window_on_off_ratio"] = lum(on["selected"]) / lum(off["selected"])
    details["neighbor_change_y"] = on["neighbor"]["relative_y"] - off["neighbor"]["relative_y"]
    details["schedule_wire_bytes"] = a.schedule.stat().st_size
    details["pass"] = min(details["lit_vs_neighbor_ratio"], details["same_window_on_off_ratio"]) >= 3.0
    (a.out / "schedule-metrics.json").write_text(json.dumps(details, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    if a.assert_gate and not details["pass"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
