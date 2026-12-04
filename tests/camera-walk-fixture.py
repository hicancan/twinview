"""Rebuild walk SDK fixtures from the same pinned map checkout as twin.pack.

The map authoring export says `level`; the published SDK entity contract says
`levels`. Copy the same polygons and graph, without changing feature IDs,
coordinates, paths, or heights. This script is for preview/tests, not release.
"""
import argparse
from collections import defaultdict
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("map_root", type=Path, help="Pinned njupt-map checkout")
    parser.add_argument("space", type=Path, help="Matching build/space/<campus> authoring output")
    parser.add_argument("out", type=Path)
    args = parser.parse_args()

    def read(path):
        return json.loads(path.read_text(encoding="utf-8"))

    entities = read(args.space / "entities.json")
    network = read(args.space / "network.json")
    if network["format"] != "wayfind-graph/2":
        raise ValueError("walking needs a canonical wayfind-graph/2 authoring output")

    index = {entity["id"]: entity for entity in entities}
    campus, = (entity["id"] for entity in entities if entity["kind"] == "campus")
    for entity in entities:
        if entity["kind"] == "floor" and "levels" not in entity:
            entity["levels"] = entity.pop("level")

    def features(layer):
        return read(args.map_root / "map" / "layers" / f"{layer}.geojson")["features"]

    def geometry(feature, **metadata):
        return {"geometry": feature["geometry"], **metadata}

    buildings = [
        geometry(feature, id=feature["properties"]["id"])
        for feature in features("buildings")
        if index.get(feature["properties"]["id"], {}).get("kind") == "building"
    ]
    by_floor = defaultdict(lambda: {"rooms": [], "cores": []})
    for layer in ("rooms", "cores"):
        for feature in features(layer):
            p = feature["properties"]
            if index.get(p["parent"], {}).get("kind") != "floor":
                continue
            key = {"id": p["id"]} if layer == "rooms" else {"kind": p["kind"]}
            by_floor[p["parent"]][layer].append(geometry(feature, **key))

    floors = {}
    for feature in features("floor_plates"):
        floor = feature["properties"]["parent"]
        if index.get(floor, {}).get("kind") != "floor":
            continue
        if floor in floors:
            raise ValueError(f"duplicate authored plate for {floor}")
        floors[floor] = {"level": index[floor]["levels"], "plate": feature["geometry"], **by_floor[floor]}

    args.out.mkdir(parents=True, exist_ok=True)
    for name, value in [
        ("entities", entities),
        ("model", {"campus": campus, "buildings": buildings, "floors": floors}),
        ("network", network),
    ]:
        (args.out / f"{name}.json").write_text(
            json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n", encoding="utf-8"
        )


if __name__ == "__main__":
    main()
