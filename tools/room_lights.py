"""Build an interval-only window-light snapshot from an authorized campus release.

This program reads local, version-pinned JSON files. It never copies names,
class IDs, teacher data, course identifiers, free-room guesses or source URLs.
"""
from __future__ import annotations

import argparse
from datetime import date
import hashlib
import json
from pathlib import Path
import re

SCHEMA = "twinview-room-lights/1"
TIMEZONE = "Asia/Shanghai"
MAX_BYTES = 8 * 1024 * 1024
MINUTES = 1440


def minute(value, *, end=False):
    match = re.fullmatch(r"(\d{1,2}):(\d{2})", value, re.ASCII) if isinstance(value, str) else None
    if match:
        hour, mins = (int(item) for item in match.groups())
        if hour < 24 and mins < 60:
            return hour * 60 + mins
        if end and hour == 24 and mins == 0:
            return MINUTES
    raise ValueError("invalid local period clock")


def canonical_id(value):
    return (isinstance(value, str) and 0 < len(value.encode("utf-8")) <= 256
            and not any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in value))


def merge(spans):
    result = []
    for start, end in sorted(spans):
        if result and start <= result[-1][1]:
            result[-1][1] = max(result[-1][1], end)
        else:
            result.append([start, end])
    return result


def compile_schedule(index, manifest, room_days, campus="仙林"):
    if not isinstance(index["rooms"], list) or not isinstance(index["periods"], list):
        raise ValueError("expected room index with rooms and periods")
    scene = manifest["rooms"]
    if not isinstance(scene, list) or not all(canonical_id(id_) for id_ in scene) or len(set(scene)) != len(scene):
        raise ValueError("scene rooms must be unique canonical IDs")
    coverage = set()
    all_rooms = set()
    for room in index["rooms"]:
        id_ = room["id"]
        if not canonical_id(id_) or id_ in all_rooms:
            raise ValueError("room index IDs must be unique and canonical")
        all_rooms.add(id_)
        if room.get("campus") == campus and room.get("listed") is True:
            coverage.add(id_)
    selected = coverage & set(scene)
    clocks = {}
    for period in index["periods"]:
        id_ = period["period"]
        if type(id_) is not int or id_ < 1 or id_ in clocks:
            raise ValueError("period IDs must be unique positive integers")
        start, end = minute(period["start"]), minute(period["end"], end=True)
        if end == start:
            raise ValueError("zero-duration period")
        clocks[id_] = start, end + (MINUTES if end < start else 0)
    if not clocks:
        raise ValueError("room index lacks a period clock")
    days = {}
    interval_count = 0
    for day in room_days:
        key = day["date"]
        if date.fromisoformat(key).isoformat() != key or key in days:
            raise ValueError("room dates must be unique canonical ISO local dates")
        used = {}
        if not isinstance(day["occupied"], dict):
            raise ValueError("room day lacks a published occupied map")
        for id_, events in day["occupied"].items():
            # Do not infer use from absence in 'free': closures, unlisted rooms,
            # unresolved rooms, and missing bookings are not lighting evidence.
            if id_ not in selected:
                continue
            if not isinstance(events, list):
                raise ValueError("room occupants must be a list")
            spans = []
            for event in events:
                period = event["periods"]
                if (not isinstance(period, list) or len(period) != 2
                        or any(type(i) is not int or i not in clocks for i in period)
                        or period[0] > period[1]):
                    raise ValueError("room occupancy refers to missing or reversed periods")
                start, end = clocks[period[0]][0], clocks[period[1]][1]
                if end <= start:
                    end += MINUTES
                if not start < end <= MINUTES * 2:
                    raise ValueError("room occupancy exceeds representable overnight duration")
                spans.append((start, end))
            if spans:
                used[id_] = merge(spans)
                interval_count += len(used[id_])
        days[key] = {"occupied": used}
    if len(days) > 370 or len(selected) >= 65535:
        raise ValueError("schedule exceeds room or date limits")
    payload = {"schema": SCHEMA, "timezone": TIMEZONE, "rooms": sorted(selected), "days": days}
    report = {
        "published_listed_campus_rooms": len(coverage),
        "scene_rooms": len(scene),
        "matched_canonical_room_ids": len(selected),
        "published_rooms_not_in_scene": len(coverage - selected),
        "days": len(days),
        "merged_intervals": interval_count,
    }
    return payload, report


def strict_object(items):
    result = {}
    for key, value in items:
        if key in result:
            raise ValueError("duplicate key in input JSON")
        result[key] = value
    return result


def load(path, source_hashes):
    raw = path.read_bytes()
    source_hashes.append({"file": path.name, "sha256": hashlib.sha256(raw).hexdigest()})
    return json.loads(raw, object_pairs_hook=strict_object)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--index", required=True, type=Path, help="published rooms/index.json")
    p.add_argument("--manifest", required=True, type=Path, help="authored manifest with canonical room IDs")
    p.add_argument("--day", type=Path, action="append", default=[], help="published dated RoomDay (repeatable)")
    p.add_argument("--campus", default="仙林", help="exact published campus ID")
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--report", type=Path, help="optional reproducibility and join counts")
    a = p.parse_args()
    hashes = []
    index, manifest = load(a.index, hashes), load(a.manifest, hashes)
    data, stats = compile_schedule(index, manifest, [load(file, hashes) for file in sorted(a.day)], a.campus)
    out = (json.dumps(data, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n").encode("utf-8")
    if len(out) > MAX_BYTES:
        raise ValueError("compiled room-light bundle exceeds byte limit")
    a.out.write_bytes(out)
    if a.report:
        a.report.write_text(json.dumps({
            **stats,
            "source_sha256": hashes,
            "output_bytes": len(out),
            "output_sha256": hashlib.sha256(out).hexdigest(),
        }, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
