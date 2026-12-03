"""Capture or grade fixed NJUPT renderer screenshots. Requires Pillow and NumPy."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parent
SETUP = json.loads((ROOT / "views.json").read_text(encoding="utf-8"))
GATES = SETUP["gates"]
DISPLAY_WEIGHTS = np.asarray([.2126, .7152, .0722], dtype=np.float32)
LEVELS = np.arange(256, dtype=np.float32) / 255
SRGB = np.where(LEVELS <= .04045, LEVELS / 12.92, ((LEVELS + .055) / 1.055) ** 2.4)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def stats(pixels):
    display = pixels @ DISPLAY_WEIGHTS
    return {
        "display_y_255": float(np.median(display)),
        "relative_y": float(np.median(SRGB[pixels] @ DISPLAY_WEIGHTS)),
        "pixels": int(display.size),
    }


def ratio(a, b):
    return (max(a, b) + .05) / (min(a, b) + .05)


def compare(a, b, minimum):
    delta = abs(a["display_y_255"] - b["display_y_255"])
    relative = ratio(a["relative_y"], b["relative_y"])
    return {
        "display_delta_255": delta,
        "relative_luminance_ratio": relative,
        "min_display_delta_255": minimum,
        "pass": delta >= minimum and relative >= GATES["relative_luminance_ratio"],
    }


def measure(path, boxes, *, scale=1, whole=True):
    with Image.open(path) as im:
        rgb = np.asarray(im.convert("RGB"))
    if rgb.shape != (SETUP["height"], SETUP["width"], 3):
        raise ValueError(f"unexpected image size: {path}: {rgb.shape}")
    regions = {}
    for name, (x0, y0, x1, y1) in boxes.items():
        regions[name] = stats(rgb[y0 * scale:y1 * scale, x0 * scale:x1 * scale])
    return regions, (stats(rgb) if whole else None)


def capture(binary, pack, camera, iso, output, grade, lights=None):
    command = [str(binary), "--data", str(pack), "--camera", str(camera),
               "--time", iso, "--out", str(output)]
    if grade is not None:
        command += ["--grade", grade]
    if lights:
        command += ["--lights", json.dumps(lights)]
    try:
        process = subprocess.run(command, check=True, capture_output=True, text=True)
    except subprocess.CalledProcessError as error:
        raise RuntimeError(f"Failed to render {output}: {error.stderr}") from error
    try:
        return json.loads(process.stdout.splitlines()[-1])
    except (ValueError, IndexError):
        raise RuntimeError(f"renderer did not report a frame: {process.stdout}") from None


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--pack", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--candidate", type=Path)
    p.add_argument("--baseline", type=Path)
    p.add_argument("--no-capture", action="store_true")
    p.add_argument("--with-window", type=Path, help="Frozen window fixture generated once from this v2 pack")
    p.add_argument("--assert-gates", action="store_true")
    p.add_argument("--renderer-revision")
    p.add_argument("--baseline-revision")
    a = p.parse_args()
    if not a.no_capture and a.candidate is None:
        p.error("--candidate is required unless --no-capture is set")
    a.out.mkdir(parents=True, exist_ok=True)
    pack_hashes = {name: digest(a.pack / name) for name in ("manifest.json", "twin.pack")}
    provenance = {"payload_sha256": pack_hashes, "views_sha256": digest(ROOT/"views.json"),
                  "backend_override": os.environ.get("WGPU_BACKEND"), "executables": {}}
    provenance["source_revisions"] = {"candidate": a.renderer_revision, "baseline": a.baseline_revision}
    for name in ("baseline", "candidate"):
        binary = getattr(a, name)
        if binary is not None:
            provenance["executables"][name] = digest(binary)
    values = {"provenance": provenance, "gates": GATES, "cases": {}, "grade": {}, "windows": {}, "daylight": {}}
    bad = []
    for view, settings in SETUP["views"].items():
        camera = a.out / f"{view}.json"
        camera.write_text(json.dumps({**settings["camera"], "width": SETUP["width"], "height": SETUP["height"]}), encoding="utf-8")
        for moment, timestamp in SETUP["times"].items():
            iso = SETUP["date"] + "T" + timestamp
            names = ("normal", "dark")
            old = a.out / f"{view}-{moment}-baseline.png"
            if a.baseline is not None and not a.no_capture and not old.exists():
                capture(a.baseline, a.pack, camera, iso, old, None)
            key = f"{view}-{moment}"
            values["cases"][key] = {}
            for grade in names:
                file = a.out / f"{view}-{moment}-{grade}.png"
                frame = None if a.no_capture else capture(a.candidate, a.pack, camera, iso, file, grade)
                r, whole = measure(file, settings["regions"], scale=SETUP["roi_scale"])
                walls = compare(r["wall"], r["ground"], GATES["wall_delta_255"])
                roads = compare(r["road"], r["grass"], GATES["road_delta_255"])
                roads["previous_30_255_pass"] = roads["display_delta_255"] >= GATES["previous_road_delta_255"] and roads["relative_luminance_ratio"] >= GATES["relative_luminance_ratio"]
                fails = [k for k, v in (("wall/ground", walls), ("road/grass", roads)) if not v["pass"]]
                if moment == "late":
                    if r["road"]["display_y_255"] < GATES["night_road_255"]:
                        fails.append("night-road-floor")
                    if whole["display_y_255"] < GATES["night_median_255"]:
                        fails.append("night-median-floor")
                bad += [f"{key}-{grade}: {name}" for name in fails]
                values["cases"][key][grade] = {"wall_ground": walls, "road_grass": roads, "regions": r,
                                                "whole": whole, "frame": frame, "failures": fails}
            results = values["cases"][key]
            if old.exists():
                region, total = measure(old, settings["regions"], scale=SETUP["roi_scale"])
                results["baseline"] = {"wall_ground": compare(region["wall"], region["ground"], GATES["wall_delta_255"]),
                                       "road_grass": compare(region["road"], region["grass"], GATES["road_delta_255"]),
                                       "regions": region, "whole": total}
                if moment == "noon":
                    with Image.open(old) as reference, Image.open(a.out / f"{view}-{moment}-normal.png") as actual:
                        data = np.abs(np.asarray(reference.convert("RGB"), dtype=np.int16)
                                      - np.asarray(actual.convert("RGB"), dtype=np.int16))
                    values["daylight"][view] = {"changed_pixels": int(np.any(data, axis=2).sum()),
                                                "max_channel_delta": int(data.max())}
            normal = results["normal"]["whole"]["display_y_255"]
            dark = results["dark"]["whole"]["display_y_255"]
            fraction = 1 - dark / max(normal, 1e-6)
            lo, hi = GATES["dark_fraction"]
            values["grade"][key] = {"dark_fraction": fraction, "pass": lo <= fraction <= hi}
            if not lo <= fraction <= hi:
                bad.append(f"{key}: dark-grade-fraction")
            failed = {g: results[g]["failures"] for g in names if results[g]["failures"]}
            print(key, failed or "rendered", flush=True)
    if a.with_window is not None:
        w = json.loads(a.with_window.read_text(encoding="utf-8"))
        if w["payload_sha256"] != pack_hashes["twin.pack"]:
            raise ValueError("window fixture belongs to a different pack")
        camera = a.out / "classroom.json"
        camera.write_text(json.dumps(w["camera"]), encoding="utf-8")
        for grade in ("normal", "dark"):
            iso = SETUP["date"] + "T" + SETUP["times"]["late"]
            file = a.out / f"classroom-{grade}-lit.png"
            off = a.out / f"classroom-{grade}-unlit.png"
            if not a.no_capture:
                capture(a.candidate, a.pack, camera, iso, file, grade, [w["room_index"]])
                capture(a.candidate, a.pack, camera, iso, off, grade)
            r, _ = measure(file, w["regions"], whole=False)
            n, _ = measure(off, w["regions"], whole=False)
            rel = (r["selected"]["relative_y"] + .05) / (r["neighbor"]["relative_y"] + .05)
            control = (r["selected"]["relative_y"] + .05) / (n["selected"]["relative_y"] + .05)
            values["windows"][grade] = {"rooms": w["rooms"], "lit_dark_ratio": rel,
                                         "same_window_on_off_ratio": control, "lit": r, "unlit": n,
                                         "pass": min(rel, control) >= GATES["lit_window_ratio"]}
            if min(rel, control) < GATES["lit_window_ratio"]:
                bad.append(f"classroom-{grade}: lit-window-ratio")
    values["failures"] = bad
    (a.out / "metrics.json").write_text(json.dumps(values, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if bad:
        print("\n".join(bad))
    if a.assert_gates and (bad or not values["windows"] or len(values["daylight"]) != len(SETUP["views"])):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
