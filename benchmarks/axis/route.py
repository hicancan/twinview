"""Freeze the south gate -> Dingxin Avenue -> library route from authored GeoJSON."""
import argparse
import hashlib
import heapq
import json
import math
from collections import defaultdict
from pathlib import Path

# Restrict the pedestrian graph to the middle campus corridor. Prefer the
# east-side leg of Dingxin Avenue, rather than cutting through the buildings.
BBOX = (118.92597, 32.10828, 118.92705, 32.11370)
AXIS = (118.926405, 32.11121)
GATE = "仙林/南门"
LIBRARY = "仙林/图书馆/entrance/02"
LAYERS = ("ways", "places", "entrances")


def distance(a, b):
    return math.hypot((a[0] - b[0]) * 94400, (a[1] - b[1]) * 111100)


def authored_route(layers):
    def point(layer, name):
        p, = [tuple(f["geometry"]["coordinates"]) for f in layers[layer]
              if f["properties"]["id"] == name]
        return p

    def inside(p):
        return BBOX[0] <= p[0] <= BBOX[2] and BBOX[1] <= p[1] <= BBOX[3]

    edges = defaultdict(list)
    for f in layers["ways"]:
        p = f["properties"]
        g = f["geometry"]
        if g["type"] != "LineString" or p["kind"] not in {
            "curated_path", "footway", "path", "pedestrian", "service", "entrance",
            "crossing", "steps", "track",
        }:
            continue
        coords = [tuple(p) for p in g["coordinates"]]
        for a, b in zip(coords, coords[1:]):
            if a == b or not (inside(a) and inside(b)):
                continue
            # Penalize unlabeled shortcuts when a parallel authored axis is available.
            length = distance(a, b)
            cost = length * (1 if p.get("name") == "鼎新大道" else 1.15)
            edges[a].append((b, cost, p["id"]))
            edges[b].append((a, cost, p["id"]))

    def snap(p, limit):
        q = min(edges, key=lambda q: (distance(p, q), q))
        if distance(p, q) > limit:
            raise ValueError(f"authored route anchor {p} is too far from walk graph")
        return q

    def snap_on_edge(p, limit):
        options = []
        for a, links in sorted(edges.items()):
            for b, cost, name in links:
                if b <= a:
                    continue
                x, y = (b[0] - a[0]) * 94400, (b[1] - a[1]) * 111100
                u = ((p[0] - a[0]) * 94400 * x + (p[1] - a[1]) * 111100 * y) / (x*x + y*y)
                u = max(0, min(1, u))
                q = a if u == 0 else b if u == 1 else tuple(x + u * (y - x) for x, y in zip(a, b))
                options.append((distance(p, q), name, a, b, q, cost, u))
        d, name, a, b, q, cost, u = min(options)
        if d > limit:
            raise ValueError(f"authored route anchor {p} is too far from a pedestrian edge")
        if q not in {a, b}:
            edges[a].append((q, cost * u, name))
            edges[b].append((q, cost * (1 - u), name))
            edges[q].extend([(a, cost * u, name), (b, cost * (1-u), name)])
        return q

    def shortest(start, end):
        queue = [(0, start)]
        best = {start: 0}
        parent = {}
        while queue:
            cost, node = heapq.heappop(queue)
            if cost != best[node]:
                continue
            if node == end:
                route = [(end, None)]
                while node != start:
                    node, way = parent[node]
                    route.append((node, way))
                return route[::-1]
            for nxt, length, way in sorted(edges[node]):
                c = cost + length
                if c < best.get(nxt, math.inf):
                    best[nxt] = c
                    parent[nxt] = (node, way)
                    heapq.heappush(queue, (c, nxt))
        raise ValueError(f"no authored pedestrian path from {start} to {end}")

    gate, library = point("places", GATE), point("entrances", LIBRARY)
    g, a, l = snap_on_edge(gate, 15), snap(AXIS, 15), snap(library, 6)
    first, second = shortest(g, a), shortest(a, l)
    path = first[:-1] + second
    if len({p for p, _ in path}) != len(path):
        raise ValueError("route doubles back across the forced middle waypoint")
    length = sum(distance(p[0], q[0]) for p, q in zip(path, path[1:]))
    if not 510 < length < 750:
        raise ValueError(f"unexpected south gate to library route length: {length:g}m")
    return {
        "anchors": {"gate": {"id": GATE, "lnglat": gate, "snap_m": distance(gate, g)},
                    "library": {"id": LIBRARY, "lnglat": library, "snap_m": distance(library, l)}},
        "axis_index": len(first) - 1,
        "points": [p for p, _ in path],
        "segment_way_ids": [w for _, w in path[:-1]],
        "approx_route_m": length,
    }


def freeze(map_root, revision):
    raw = {n: (map_root / "map" / "layers" / f"{n}.geojson").read_bytes() for n in LAYERS}
    return {
        "format": "twinview-axis-route/1", "map_revision": revision,
        "source_sha256": {n: hashlib.sha256(v).hexdigest() for n, v in raw.items()},
        **authored_route({n: json.loads(v)["features"] for n, v in raw.items()}),
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--map", required=True, type=Path)
    p.add_argument("--map-revision", required=True)
    p.add_argument("--out", required=True, type=Path)
    args = p.parse_args()
    args.out.write_text(json.dumps(freeze(args.map, args.map_revision),
                                   indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
