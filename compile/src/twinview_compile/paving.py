"""Topological dry paving. Input polygons are map-derived, in local projected metres.

A zone's boundary is independent of its colours. At a horizontal point there
is one dry support: carriageways and non-paved reserves win, then the ordered
zones, then ordinary walkways/ground. Inlays change material, not elevation.
"""
from __future__ import annotations

from dataclasses import dataclass
from math import isfinite
from shapely import union_all
from shapely.geometry import GeometryCollection, shape


def _polygons(geom):
    if geom.is_empty:
        return
    if geom.geom_type == 'Polygon':
        if geom.area > 0:
            yield geom
    else:
        for part in getattr(geom, 'geoms', ()):
            yield from _polygons(part)


@dataclass(frozen=True)
class Zone:
    key: str
    role: str
    boundary: object
    inlay: object
    material: str | None = None  # optional verifiable stone edging instead of the field fabric


@dataclass(frozen=True)
class PhysicalPaving:
    # footprint and faces use the same exact boundaries (no independent simplification).
    footprint: object
    faces: tuple  # [(material, polygon, physical lift in metres)]
    contributions: dict  # {zone id: m² after all cuts}


def partition(zones, reserved, policy):
    """Assign exactly one owner and material to each square metre inside a zone."""
    order = tuple(policy['zone_priority'])
    if len(order) != len(set(order)):
        raise ValueError('duplicate paving zone priority')
    if len({z.key for z in zones}) != len(zones):
        raise ValueError('duplicate paving zone id')
    if any(z.role not in order for z in zones):
        raise ValueError('unranked paving zone role')
    body, trim = policy['field_material'], policy['inlay_material']
    if not body or not trim or body == trim:
        raise ValueError('paving field and inlay must have different material ids')
    covers, fields, kept = [], {}, {}
    taken = reserved
    for z in sorted(zones, key=lambda z: (order.index(z.role), z.key)):
        if not z.boundary.is_valid or not z.inlay.is_valid or not isfinite(z.boundary.area):
            raise ValueError(f'invalid paving zone: {z.key}')
        footprint = union_all(list(_polygons(z.boundary.difference(taken))))
        kept[z.key] = footprint.area
        if footprint.is_empty:
            continue
        inlay = footprint.intersection(z.inlay)
        fields.setdefault(z.material or body, []).extend(_polygons(footprint.difference(inlay)))
        fields.setdefault(trim, []).extend(_polygons(inlay))
        covers.append(footprint)
        taken = taken.union(footprint)
    # All faces are on the common physical grade. Constructing a paint layer
    # on top of an overlapping base fabricates a step at real pedestrian joins.
    faces = tuple((m, p, 0.) for m, group in sorted(fields.items())
                  for p in _polygons(union_all(group)))
    return PhysicalPaving(union_all(covers), faces, kept)


def build_paving(layers, local, rules, area, forecourt_entries, *, carriageway=None, reserved_surfaces=()):
    """Derive map-anchored zones once, not from a second set of copied vertices."""
    from .forecourt import layout
    from .landmarks import surface_details

    zones = []
    surface_details(layers, local, rules.get('landmark_detail'), area, paved_zones=zones)
    layout(layers, local, forecourt_entries, rules, paved_zones=zones)
    if not zones:
        return PhysicalPaving(GeometryCollection(), (), {})
    policy = rules['paving_partition']
    extent = union_all([z.boundary for z in zones]).envelope
    reserve = [g for g in reserved_surfaces if g.intersects(extent)]
    for name in policy['reserve_layers']:
        for f in layers[name]:
            g = local(shape(f['geometry']))
            if g.intersects(extent):
                reserve.append(g)
    if carriageway is None:
        # Standalone use, e.g. an author audit without an assembled road mesh.
        # The integrated compiler passes its *exact* class-width road footprint.
        for f in layers['ways']:
            r = rules['ways'].get(f['properties']['kind'])
            if not r or r['material'] not in policy['carriageway_materials']:
                continue
            g = local(shape(f['geometry']))
            width = r['width_m']
            if g.distance(extent) <= width / 2:
                reserve.append(g.buffer(width / 2, cap_style='flat', join_style='mitre'))
    elif not carriageway.is_empty:
        reserve.append(carriageway.intersection(extent))
    return partition(zones, union_all(reserve), policy)
