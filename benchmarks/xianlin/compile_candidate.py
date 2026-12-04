#!/usr/bin/env python3
"""Rebuild an Xianlin evidence pack without editing the authored map checkout."""
import argparse
import functools
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def file_sha(path):
    with path.open("rb") as fh:
        return hashlib.file_digest(fh, "sha256").hexdigest()


def revision(repo):
    return subprocess.check_output(["git", "-C", str(repo), "rev-parse", "HEAD"],
                                   text=True).strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--map", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="empty output directory")
    parser.add_argument("--vegetation", type=Path, help="normalized author inventory, not raw imagery")
    parser.add_argument("--baked-ground-light", action="store_true")
    args = parser.parse_args()
    map_repo = args.map.resolve(strict=True)
    out = args.out.resolve()
    tw = Path(__file__).resolve().parents[2]
    if out.is_relative_to(map_repo) or out.is_relative_to(tw):
        parser.error("place output outside the source checkouts")
    if out.exists() and any(out.iterdir()):
        parser.error("the output directory is not empty")
    out.mkdir(parents=True, exist_ok=True)
    sys.path[:0] = [str(map_repo), str(tw / "compile" / "src")]
    from src.twin import __main__ as adapter

    inputs = {"map": revision(map_repo), "twinview": revision(tw),
              "baked_ground_light": args.baked_ground_light}
    if args.vegetation:
        source = args.vegetation.resolve(strict=True)
        if source.suffix.lower() != ".geojson":
            parser.error("--vegetation must be normalized GeoJSON")
        inputs["vegetation_sha256"] = file_sha(source)
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        stage = None
        if args.vegetation:
            stage = Path(scratch) / "twin"
            shutil.copytree(map_repo / "twin", stage)
            shutil.copyfile(source, stage / "landscape" / "vegetation.geojson")
        original = adapter.compile_scene

        @functools.wraps(original)
        def compile_evidence(**kwargs):
            if stage is not None:
                kwargs["source"] = stage
            if args.baked_ground_light:
                kwargs["baked_ground_light"] = True
            return original(**kwargs)

        adapter.compile_scene = compile_evidence
        sys.argv = [sys.argv[0], "--out", str(out), "--world-report", str(out / "world-report.json")]
        adapter.main()
    record = {"inputs": inputs, "files": {}}
    for name in ("manifest.json", "twin.pack", "world-report.json"):
        path = out / name
        record["files"][name] = {"bytes": path.stat().st_size, "sha256": file_sha(path)}
    (out / "rebuild-receipt.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
