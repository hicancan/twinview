"""Disjoint wet masks for composing background terrain with authored levels.

No priority is implied by an identifier, ring area, input order or source age.
If a location has incompatible water levels we know it is wet but do not know
the free-surface height. Supplying a colour, a dry grade or a navigable plane
there would all invent information. The caller must withhold those faces.
"""
from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
from math import isfinite

from shapely import STRtree, get_parts, union_all
from shapely.geometry import Point, Polygon, shape


@dataclass(frozen=True)
class Body:
    key: str
    polygon: object
    level_m: float


@dataclass(frozen=True)
class Overlap:
    keys: tuple[str, str]
    levels_m: tuple[float, float]
    polygon: object


@dataclass
class Partition:
    wet: object                   # subtract from dry ground including conflicts
    by_level: dict[float, object] # disjoint interiors; draw each horizontal patch once
    uncertain: object             # unresolved wet polygons; never imply a free surface
    overlaps: tuple[Overlap, ...] # keep original IDs and levels, including equal cases

    def at(self, x, y):
        """Return ('dry', None), ('wet', local Z) or ('uncertain', None).
        A shared edge between distinct known levels is not assigned by order.
        """
        p = Point(x, y)
        if not self.wet.covers(p):
            return "dry", None
        if self.uncertain.covers(p):
            return "uncertain", None
        hits = [z for z, geom in self.by_level.items() if geom.covers(p)]
        return ("wet", hits[0]) if len(hits) == 1 else ("uncertain", None)


def polygonal(g):
    """Retain areal pieces only, including nested GeometryCollections and holes."""
    if g.is_empty:
        return Polygon()
    if g.geom_type == "Polygon":
        return g
    if g.geom_type not in ("MultiPolygon", "GeometryCollection"):
        return Polygon()
    return union_all([polygonal(p) for p in get_parts(g)])


def partition(bodies, *, clip=None):
    """Resolve constant water planes using the original levels already in scene metres.

    Handles islands, shared edges, triple overlaps, clip edges and exact-level
    duplicates. No tolerance is used to declare *distinct* authored levels
    equal. Pass physical water contours (the same simplified ones the near
    terrain consumes) when using this to emit meshes; compare the original
    authored outlines separately when reporting source fidelity.
    """
    records = []
    seen = set()
    for b in sorted(bodies, key=lambda b: b.key):
        if not b.key or b.key in seen or not isfinite(b.level_m):
            raise ValueError("water identities must be unique and levels finite")
        if b.polygon.geom_type not in ("Polygon", "MultiPolygon") or not b.polygon.is_valid:
            raise ValueError(f"{b.key}: water needs a valid polygon")
        seen.add(b.key)
        geom = b.polygon if clip is None else polygonal(b.polygon.intersection(clip))
        if not geom.is_empty:
            records.append(Body(b.key, geom, b.level_m))
    tree = STRtree([r.polygon for r in records])
    groups = defaultdict(list)
    overlaps = []
    conflicts = []
    for i, r in enumerate(records):
        groups[r.level_m].append(r.polygon)
        for j in sorted(tree.query(r.polygon, predicate="intersects")):
            if j <= i:
                continue
            s = records[j]
            shared = polygonal(r.polygon.intersection(s.polygon))
            if shared.is_empty or shared.area == 0:
                continue
            overlaps.append(Overlap((r.key, s.key), (r.level_m, s.level_m), shared))
            if r.level_m != s.level_m:
                conflicts.append(shared)
    uncertain = union_all(conflicts)
    known = {z: polygonal(union_all(parts).difference(uncertain)) for z, parts in sorted(groups.items())}
    return Partition(union_all([r.polygon for r in records]), known, uncertain, tuple(overlaps))


def water_contour(projected, *, retaining=False):
    """The same topology-preserving metre tolerance in near and regional meshes."""
    return projected.simplify(.25 if retaining else .36, preserve_topology=True)


def from_layers(features, local, levels, *, retaining_keys=(), clip=None):
    """Collect the physical rings and already-datum-converted water controls.

    `levels` is Terrain.water_m: {id: (control_point, local_surface_z)}.
    Do not copy heights to author polygons or sample them from the DEM.
    """
    keys = set(retaining_keys)
    bodies = []
    recorded = set()
    for f in features:
        key = f["properties"]["id"]
        if key not in levels:
            raise ValueError(f"{key}: missing authored water level")
        spot, z = levels[key]
        contour = water_contour(local(shape(f["geometry"])), retaining=key in keys)
        if not contour.covers(spot):
            raise ValueError(f"{key}: control outside physical water contour")
        bodies.append(Body(key, contour, z))
        recorded.add(key)
    if recorded != levels.keys():
        raise ValueError("water control without a mapped body")
    return partition(bodies, clip=clip)
