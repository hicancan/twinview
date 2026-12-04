#!/usr/bin/env python3
"""Capture a pinned baseline/candidate pair using identical native offscreen inputs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def file_receipt(path):
    return {"sha256": digest(path), "bytes": path.stat().st_size}


def write_json(path, obj):
    path.write_text(json.dumps(obj, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def run(command, error_path):
    # wait4 returns this child process' peak RSS; RUSAGE_CHILDREN is cumulative.
    with tempfile.TemporaryFile() as stdout, error_path.open("wb") as stderr:
        proc = subprocess.Popen(command, stdout=stdout, stderr=stderr)
        _, status, usage = os.wait4(proc.pid, 0)
        proc.returncode = os.waitstatus_to_exitcode(status)
        if proc.returncode:
            raise SystemExit(f"renderer failed ({proc.returncode}); see {error_path}")
        stdout.seek(0)
        return json.load(stdout), usage.ru_maxrss


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--baseline-render", type=Path, required=True)
    p.add_argument("--candidate-render", type=Path, required=True)
    p.add_argument("--baseline-pack", type=Path, required=True)
    p.add_argument("--candidate-pack", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--view", action="append", choices=("gate", "library", "shore"))
    p.add_argument("--extra-camera", action="append", default=[], metavar="NAME=FILE",
                   help="additional already-registered renderer camera, copied unchanged")
    p.add_argument("--time", action="append", choices=("pre-dawn", "after-dawn", "noon", "twilight", "late"))
    p.add_argument("--bench", action="store_true", help="also run the native 30-second fixed orbit")
    args = p.parse_args()
    args.out = args.out.absolute()
    args.out.mkdir(parents=True, exist_ok=True)
    profiles = Path(__file__).resolve().parents[1] / "night" / "views.json"
    spec = json.loads(profiles.read_text(encoding="utf-8"))
    views = {}
    for view in args.view or ("gate", "library", "shore"):
        target = args.out / f"{view}.json"
        write_json(target, spec["views"][view]["camera"] | {
            "width": spec["width"], "height": spec["height"]})
        views[view] = target
    for entry in args.extra_camera:
        name, sep, origin = entry.partition("=")
        if not sep or not re.fullmatch(r"[a-z][a-z0-9-]{0,40}", name) or name in views:
            p.error("expected a unique NAME=FILE with a lowercase camera name")
        target = args.out / f"{name}.json"
        target.write_bytes(Path(origin).read_bytes())
        views[name] = target
    receipt = {"mode": "native offscreen diagnostic (not a target hardware result)",
               "view_profile": file_receipt(profiles), "pairs": {}}
    for role in ("baseline", "candidate"):
        bin_path = getattr(args, f"{role}_render").resolve(strict=True)
        pack = getattr(args, f"{role}_pack").resolve(strict=True)
        out = args.out / role
        out.mkdir(exist_ok=True)
        run_prefix = [str(bin_path), "--data", str(pack)]
        row = {"renderer": file_receipt(bin_path), "manifest": file_receipt(pack / "manifest.json"),
               "pack": file_receipt(pack / "twin.pack"), "captures": {}}
        for view, camera in views.items():
            for label in args.time or ("noon", "late"):
                name = f"{view}-{label}"
                image = out / f"{name}.png"
                instant = spec["date"] + "T" + spec["times"][label]
                result, rss = run(run_prefix + ["--camera", str(camera), "--time", instant,
                                                "--out", str(image)], out / f"{name}.stderr")
                result.pop("out", None)
                row["captures"][name] = {"time": instant, "camera": file_receipt(camera),
                                          "image": file_receipt(image), "peak_rss_kib": rss,
                                          "render": result}
        if args.bench:
            instant = spec["date"] + "T" + spec["times"]["noon"]
            result, rss = run(run_prefix + ["--bench", "--width", "960", "--height", "540",
                                             "--time", instant], out / "bench.stderr")
            row["orbit"] = {"peak_rss_kib": rss, "render": result}
        receipt["pairs"][role] = row
    if set(receipt["pairs"]["baseline"]["captures"]) != set(receipt["pairs"]["candidate"]["captures"]):
        raise SystemExit("capture names changed between runs")
    write_json(args.out / "pair-receipt.json", receipt)


if __name__ == "__main__":
    main()
