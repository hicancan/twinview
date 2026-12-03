"""Resolve a door registry against existing authored walls and walk-storey heights."""
from __future__ import annotations

from collections import Counter, defaultdict
from itertools import pairwise
import math

from shapely.geometry import Point, LineString, shape
from shapely.geometry.polygon import orient

FORMAT = 'twinview-doors/1'
CONTACT_M = .015  # coordinate rounding, not a search radius or a clearance margin
FRAME_M = .02
OPENING_HEIGHT_M = 2.08
MAX_DOORS = 8192


def _text(value):
    return isinstance(value, str) and 0 < len(value) <= 256


def _number(value):
    return type(value) in (int, float) and math.isfinite(value)


def _polygons(g):
    if g is None or not g.is_valid or g.is_empty:
        return ()
    if g.geom_type == 'Polygon':
        return (g,)
    return tuple(g.geoms) if g.geom_type == 'MultiPolygon' else ()


def _wall_span(point, polygon, width):
    """Clear opening on one supported edge, with the owning side on the left."""
    walls = []
    for poly in _polygons(polygon):
        poly = orient(poly, sign=1)
        for ring in (poly.exterior, *poly.interiors):
            for a, b in pairwise(ring.coords):
                edge = LineString((a, b))
                if edge.length > 1e-6 and edge.distance(point) <= CONTACT_M:
                    walls.append((edge, edge.project(point)))
    # Conflicting near faces at a real corner are not a wall model.
    if len(walls) != 1:
        return None
    edge, at = walls[0]
    reserve = width * .5 + FRAME_M
    if not reserve <= at <= edge.length - reserve:
        return None
    return tuple(edge.interpolate(at + dx).coords[0] for dx in (-width * .5, width * .5))


def _coincident(old, new):
    # Small projection agreement only; never substitute a visibly inset wall.
    return all(math.dist(a, b) <= .00075 for a, b in zip(old, new, strict=True))


def resolve(features, *, records, rooms, plates, footprints, masses, bases, terrain, local, storeys):
    """Return the apertures and held reasons; no data or layer is altered."""
    if not isinstance(features, list) or len(features) > MAX_DOORS:
        raise ValueError('invalid door registry budget')
    room_by_id = {rid: (floor, poly) for rid, floor, poly in rooms}
    parsed, ids, contacts = [], set(), set()
    for f in features:
        p, g = f.get('properties', {}), f.get('geometry', {})
        did, bid, fid, level = (p.get(k) for k in ('id', 'building', 'floor', 'level'))
        room, entrance = p.get('room'), p.get('entrance')
        inferred, width, source = p.get('inferred'), p.get('width_m'), p.get('source')
        anchor = g.get('coordinates', ())
        closed = p.get('closed', False)
        if (f.get('type') != 'Feature' or not all(_text(v) for v in (did, bid, fid))
                or bid not in records or fid not in plates or fid.rpartition('/')[0] != bid
                or did in ids or type(level) is not int or not -256 <= level <= 256 or level == 0
                or ((room is None) == (entrance is None))
                or (room is not None and (room not in room_by_id or room_by_id[room][0] != fid))
                or (entrance is not None and not _text(entrance))
                or type(inferred) is not bool or type(closed) is not bool
                or not isinstance(source, dict) or not _text(source.get('position')) or not _text(source.get('width'))
                or not _number(width) or not .49 <= width <= 4.
                or g.get('type') != 'Point' or not isinstance(anchor, list) or len(anchor) != 2
                or not all(_number(v) for v in anchor) or not -180 <= anchor[0] <= 180
                or not -90 <= anchor[1] <= 90):
            raise ValueError(f'{did}: invalid door identity, scope, dimensions or provenance')
        contact = bid, level, *(round(x, 7) for x in anchor)
        if contact in contacts:
            raise ValueError(f'{did}: duplicate door contact on a storey')
        ids.add(did)
        contacts.add(contact)
        parsed.append((did, bid, fid, level, room, entrance, inferred, width, closed, anchor))

    apertures, held = [], {}
    for did, bid, fid, level, room, entrance, inferred, width, closed, anchor in sorted(parsed):
        props = records[bid]['properties']
        levels = props.get('levels')
        heights = props.get('storey_heights_m')
        if type(levels) is not int or heights is None or not 1 <= level <= levels:
            # A stable basement label alone does not publish below-grade Z.
            held[did] = 'no_authored_walk_storey_height'
            continue
        base, storey = storeys({}, levels, props['height_m'], authored=heights)[level - 1]
        base += bases[bid]
        if storey < OPENING_HEIGHT_M + FRAME_M:
            held[did] = 'insufficient_storey_height'
            continue
        point = local(Point(anchor))
        span = _wall_span(point, room_by_id[room][1] if room else plates[fid], width)
        if span is None:
            held[did] = 'no_unique_centered_wall'
            continue
        if entrance:
            # The physical rim and the visible shell must witness the same wall.
            rim = _wall_span(point, footprints[bid], width)
            witnesses = [
                shell for polygon, lo, hi in masses.get(bid, ())
                if bases[bid] + lo <= base + CONTACT_M
                and base + OPENING_HEIGHT_M <= bases[bid] + hi
                and (shell := _wall_span(point, polygon, width)) is not None
                and _coincident(span, shell)
            ]
            if rim is None or not _coincident(span, rim) or len(witnesses) != 1:
                held[did] = 'plate_footprint_or_shell_disagree'
                continue
            z = terrain.ground(*point.coords[0])
            if not math.isfinite(z) or abs(z - base) > .30:
                held[did] = 'no_supported_grade_at_threshold'
                continue
            if not terrain.active:
                held[did] = 'no_authored_exterior_terrain'
                continue
            # The final exterior span follows the actual rendered wall location.
            span = witnesses[0]
        aperture = dict(id=did, building=bid, floor=fid, level=level,
                        inferred=inferred, closed=closed, anchor=anchor,
                        span=[list(p) for p in span], base_m=base, height_m=OPENING_HEIGHT_M)
        aperture['room' if room else 'entrance'] = room or entrance
        apertures.append(aperture)

    # An inferred opening is never unioned with an overlapping candidate, which
    # would silently create a wider door that no individual record supports.
    by_owner = defaultdict(list)
    for row in apertures:
        by_owner[(row['floor'], row.get('room'))].append(row)
    for group in by_owner.values():
        for i, row in enumerate(group):
            segment = LineString(row['span'])
            for other in group[i + 1:]:
                if segment.distance(LineString(other['span'])) < 2 * FRAME_M - 1e-7:
                    held[row['id']] = held[other['id']] = 'overlapping_door_frames'
    return [row for row in apertures if row['id'] not in held], held


def report(rows, held):
    return {'registered': len(rows) + len(held),
            'apertures': {'room': sum('room' in d for d in rows), 'exterior': sum('entrance' in d for d in rows)},
            'held_by_reason': dict(sorted(Counter(held.values()).items())),
            'held': dict(sorted(held.items()))}


def frame_for(row):
    """A right-handed wall frame (along the aperture, inward, up)."""
    (x, y), (u, v) = row['span']
    width = math.hypot(u - x, v - y)
    return x, y, (u - x) / width, (v - y) / width, width


def _clip(loop, axis, bound, keep_above):
    """Clip an attributed polygon against one plane in wall coordinates."""
    if not loop:
        return []
    new = []
    a = loop[-1]
    da = (a[axis] - bound) * (1 if keep_above else -1)
    for b in loop:
        db = (b[axis] - bound) * (1 if keep_above else -1)
        if (da < 0) != (db < 0):
            t = da / (da - db)
            new.append(tuple(u + (v - u) * t for u, v in zip(a, b, strict=True)))
        if db >= 0:
            new.append(b)
        a, da = b, db
    return new


def _parts_at(part, row, base):
    x, y, dx, dy, _ = frame_for(row)
    z0 = row['base_m'] - base
    return [(dx*(px-x) + dy*(py-y), -dy*(px-x) + dx*(py-y), pz-z0, u, v, ao)
            for (px, py, pz), (u, v), ao in zip(part.positions, part.uvs, part.ao, strict=True)]


def _planes(width, height, depth):
    return ((0, 0., True), (0, width, False), (1, -depth, True),
            (1, depth, False), (2, 1e-6, True), (2, height, False))


def _inside(loop, planes):
    for axis, at, above in planes:
        loop = _clip(loop, axis, at, above)
    return loop


def _has_area(loop):
    if len(loop) < 3:
        return False
    a = loop[0]
    for b, c in pairwise(loop[1:]):
        u, v = [b[i]-a[i] for i in range(3)], [c[i]-a[i] for i in range(3)]
        if math.hypot(u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]) > 1e-10:
            return True
    return False


def cut_exterior(parts, row, base):
    """Subtract a registered opening from one LOD of a confirmed straight shell.

    Preserve each uncut triangle byte-for-byte. If a deeper unrelated feature
    obstructs the transition, don't cut either LOD or publish the proposed hole.
    """
    from .mesh import Part
    x, y, dx, dy, width = frame_for(row)
    z0, height = row['base_m'] - base, row['height_m']
    shell, corridor = _planes(width, height, .12), _planes(width, height, .30)
    fragments, saw_wall = {}, False
    for material, part in parts.items():
        result = Part(part.material)
        coords = _parts_at(part, row, base)
        for i in range(0, len(coords), 3):
            q = coords[i:i + 3]
            near = _inside(q, corridor)
            if not _has_area(near):
                result.positions.extend(part.positions[i:i + 3])
                result.uvs.extend(part.uvs[i:i + 3])
                result.ao.extend(part.ao[i:i + 3])
                continue
            if any(abs(v[1]) > .12 + 1e-7 for v in near):
                return None
            saw_wall |= any(abs(p[1]) < .015 for p in near)
            for axis, value, above in shell:
                outside = _clip(q, axis, value, not above)
                if _has_area(outside):
                    for a, b in pairwise(outside[1:]):
                        tri = (outside[0], a, b)
                        if _has_area(tri):
                            result.tri(*[(x+dx*u-dy*v, y+dy*u+dx*v, z0+w) for u, v, w, *_ in tri],
                                       *[(p[3], p[4]) for p in tri], tuple(p[5] for p in tri))
                q = _clip(q, axis, value, above)
                if not q:
                    break
        fragments[material] = result
    return fragments if saw_wall else None


def component_blocks(parts, placement, row, base):
    """Don't remove or hide independent authored props to make a portal fit."""
    from .mesh import Part
    _, _, _, _, width = frame_for(row)
    planes = _planes(width, row['height_m'], .30)
    sine, cosine = math.sin(placement.yaw), math.cos(placement.yaw)
    for _, original in parts:
        if not original.positions:
            continue
        part = Part(original.material, [
            (placement.x+cosine*x-sine*y, placement.y+sine*x+cosine*y, placement.z+z)
            for x, y, z in original.positions
        ], original.uvs, original.ao)
        vertices = _parts_at(part, row, base)
        if any(_has_area(_inside(vertices[i:i + 3], planes)) for i in range(0, len(vertices), 3)):
            return True
    return False
