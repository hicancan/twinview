"""Resolve a door registry against existing authored walls and walk-storey heights."""
from __future__ import annotations

from collections import Counter, defaultdict
from itertools import pairwise
import math

from shapely.geometry import Point, LineString, Polygon
from shapely.geometry.polygon import orient

FORMAT = 'twinview-doors/1'
CONTACT_M = .015  # coordinate rounding, not a search radius or a clearance margin
FRAME_M = .02
LEAF_THICKNESS_M = .06
OPENING_HEIGHT_M = 2.08
MAX_DOORS = 8192
MAX_SHELL_PROJECTION_M = 1.35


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


def _inferred_reveal(point, plate, outline, solids, approaches, width, local):
    """Witness one physical approach and one existing facade, not the closest wall in all directions.

    The directed portal stays centred on the exact typed graph point. A wall
    offset or corner may be covered only by a finite local reveal.
    """
    if not approaches or point.distance(plate.boundary) > CONTACT_M or point.distance(outline.boundary) > CONTACT_M:
        return None
    px, py = point.coords[0]

    def directions(values):
        for anchor in values:
            x, y = local(Point(anchor)).coords[0]
            size = math.hypot(x-px, y-py)
            if size > .015:
                yield ((x-px)/size, (y-py)/size)
    outside = tuple(directions(approaches.get('outside', ())))
    inside = tuple(directions(approaches.get('inside', ())))
    if not outside or not inside:
        return None
    choices = []
    for solid in solids:
        for poly in _polygons(solid):
            poly = orient(poly, sign=1)
            for ring in (poly.exterior, *poly.interiors):
                for (ax,ay), (bx,by) in pairwise(ring.coords):
                    length = math.hypot(bx-ax, by-ay)
                    if length < width + 2 * FRAME_M:
                        continue
                    wx,wy = (bx-ax)/length,(by-ay)/length
                    wall_nx,wall_ny = -wy,wx
                    for turn in (0.,5.,-5.,10.,-10.,15.,-15.,20.,-20.):
                        # Near a real model corner the graph may bend around
                        # the return. The smallest proven turn is allowed,
                        # still on this existing facade and exact anchor.
                        sine,cosine = math.sin(math.radians(turn)),math.cos(math.radians(turn))
                        nx,ny = wall_nx*cosine-wall_ny*sine,wall_ny*cosine+wall_nx*sine
                        dx,dy = ny,-nx
                        out_score = max(-nx*u-ny*v for u,v in outside)
                        in_score = max(nx*u+ny*v for u,v in inside)
                        if out_score < .72 or in_score < -.15:
                            continue
                        ratio = nx*wall_nx+ny*wall_ny
                        projection = ((ax-px)*wall_nx+(ay-py)*wall_ny)/ratio
                        at = (px+nx*projection-ax)*wx+(py+ny*projection-ay)*wy
                        if not 0. <= at <= length or abs(projection) > MAX_SHELL_PROJECTION_M:
                            continue
                        normal_pt = lambda d: Point(px+nx*d,py+ny*d)
                        if not (
                           poly.contains(normal_pt(projection + .04))
                           and not poly.covers(normal_pt(projection - .04))
                           and plate.contains(normal_pt(.45))
                           and not outline.covers(normal_pt(-.45))
                        ):
                            continue
                        half = width*.5
                        span = [[px-dx*half,py-dy*half],[px+dx*half,py+dy*half]]
                        caps = [((ax-x)*wall_nx+(ay-y)*wall_ny)/ratio for x,y in span]
                        # Only the actual intersected wall and its ordinary
                        # 30cm facade relief, plus a body-sized inner return.
                        reveal = [min(-.12,min(caps)-.33), max(.53,max(caps)+.12)]
                        if reveal[0] < -1.85 or reveal[1] > 1.85:
                            continue
                        choices.append((abs(turn),out_score,abs(projection),span,reveal,projection,caps))
    if not choices:
        return None
    choices.sort(key=lambda c: (c[0], -c[1],c[2],c[3]))
    _, _, _, span, reveal, setback, jamb_depths = choices[0]
    return span, reveal, setback, jamb_depths


def resolve(features, *, records, rooms, plates, footprints, masses, bases, terrain, local, storeys,
            approaches=None):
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
        height, leaves = p.get('height_m', OPENING_HEIGHT_M), p.get('leaves', 1)
        reveal_ok = (entrance is not None and inferred and source.get('width') == 'owner_nominal_double_leaf'
                     if isinstance(source, dict) else False)
        if (f.get('type') != 'Feature' or not all(_text(v) for v in (did, bid, fid))
                or bid not in records or fid not in plates or fid.rpartition('/')[0] != bid
                or did in ids or type(level) is not int or not -256 <= level <= 256 or level == 0
                or ((room is None) == (entrance is None))
                or (room is not None and (room not in room_by_id or room_by_id[room][0] != fid))
                or (entrance is not None and not _text(entrance))
                or type(inferred) is not bool or type(closed) is not bool
                or not _number(height) or not 1.8 <= height <= 5.
                or type(leaves) is not int or leaves not in (1, 2)
                or not _number(width) or not .49 <= width <= 4.
                or (reveal_ok and (abs(width-1.8) > 1e-8 or abs(height-2.4) > 1e-8 or leaves != 2))
                or not isinstance(source, dict) or not _text(source.get('position')) or not _text(source.get('width'))
                or g.get('type') != 'Point' or not isinstance(anchor, list) or len(anchor) != 2
                or not all(_number(v) for v in anchor) or not -180 <= anchor[0] <= 180
                or not -90 <= anchor[1] <= 90):
            raise ValueError(f'{did}: invalid door identity, scope, dimensions or provenance')
        contact = bid, level, *(round(x, 7) for x in anchor)
        if contact in contacts:
            raise ValueError(f'{did}: duplicate door contact on a storey')
        ids.add(did)
        contacts.add(contact)
        parsed.append((did, bid, fid, level, room, entrance, inferred, width, closed, anchor,
                       height, leaves, reveal_ok))

    apertures, held = [], {}
    for did, bid, fid, level, room, entrance, inferred, width, closed, anchor, height, leaves, reveal_ok in sorted(parsed):
        props = records[bid]['properties']
        levels = props.get('levels')
        heights = props.get('storey_heights_m')
        if type(levels) is not int or heights is None or not 1 <= level <= levels:
            # A stable basement label alone does not publish below-grade Z.
            held[did] = 'no_authored_walk_storey_height'
            continue
        base, storey = storeys({}, levels, props['height_m'], authored=heights)[level - 1]
        base += bases[bid]
        if storey < height + FRAME_M:
            held[did] = 'insufficient_storey_height'
            continue
        point = local(Point(anchor))
        details = {}
        if reveal_ok:
            solids = [polygon for polygon, lo, hi in masses.get(bid, ())
                      if bases[bid]+lo <= base+CONTACT_M and base+height <= bases[bid]+hi]
            witness = _inferred_reveal(point, plates[fid], footprints[bid], solids,
                                       (approaches or {}).get(did), width, local)
            if witness is None:
                held[did] = 'no_bounded_graph_aligned_shell_reveal'
                continue
            span, reveal, setback, caps = witness
            details.update(reveal_m=reveal, shell_setback_m=setback,
                           jamb_depths_m=caps)
        else:
            span = _wall_span(point, room_by_id[room][1] if room else plates[fid], width)
            if span is None:
                held[did] = 'no_unique_centered_wall'
                continue
            if entrance:
                rim = _wall_span(point, footprints[bid], width)
                witnesses = [
                    shell for polygon, lo, hi in masses.get(bid, ())
                    if bases[bid] + lo <= base + CONTACT_M and base + height <= bases[bid] + hi
                    and (shell := _wall_span(point, polygon, width)) is not None
                    and _coincident(span, shell)
                ]
                if rim is None or not _coincident(span, rim) or len(witnesses) != 1:
                    held[did] = 'plate_footprint_or_shell_disagree'
                    continue
                z = terrain.ground(*point.coords[0])
                if not math.isfinite(z) or abs(z - base) > .30 or not terrain.active:
                    held[did] = 'no_supported_grade_at_threshold'
                    continue
                span = witnesses[0]
        aperture = dict(id=did, building=bid, floor=fid, level=level, inferred=inferred,
                        closed=closed, anchor=anchor, span=[list(p) for p in span], base_m=base,
                        height_m=height, leaves=leaves, **details)
        aperture['room' if room else 'entrance'] = room or entrance
        if room and not closed:
            # The inferred leaf is parked on the owning side, not protruding
            # into the declared clear span. Use the other jamb if the first
            # intersects a short return of this same room.
            polygon = room_by_id[room][1]
            a, b, dx, dy, opening = frame_for(aperture)
            def park_ok(at):
                corner = [(a+dx*x-dy*y,b+dy*x+dx*y)
                          for x,y in [(at[0],.001),(at[1],.001),(at[1],opening),(at[0],opening)]]
                return polygon.covers(Polygon(corner))
            if not park_ok((-LEAF_THICKNESS_M,0.)):
                if not park_ok((opening,opening+LEAF_THICKNESS_M)):
                    held[did] = 'no_leaf_parking_space_on_owning_side'
                    continue
                aperture['hinge_at_end'] = True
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


def boxes(row):
    """Same wall-local structural boxes used by the Rust overlay and body tests."""
    _,_,_,_,w = frame_for(row)
    h = row['height_m']
    thickness, depth = LEAF_THICKNESS_M, (-.0525,.0525)
    yield 'frame', (-FRAME_M,0.),depth,(0.,h+FRAME_M)
    yield 'frame', (w,w+FRAME_M),depth,(0.,h+FRAME_M)
    yield 'frame', (0.,w),depth,(h,h+FRAME_M)
    setback = row.get('shell_setback_m', 0.)
    for setback,x in zip(row.get('jamb_depths_m',(setback,setback)),
                          [(-FRAME_M,0.),(w,w+FRAME_M)],strict=True):
        if abs(setback) > .001:
            yield 'frame', x,(min(setback,0.),max(setback,0.)),(0.,h)
    setback = row.get('shell_setback_m',0.)
    if abs(setback) > .001:
        yield 'frame', (0.,w),(min(setback,0.),max(setback,0.)),(h,h+FRAME_M)
    if row.get('leaves',1) == 2:
        if row['closed']:
            yield 'leaf', (0.,w*.5-.004),(-thickness*.5,thickness*.5),(0.,h)
            yield 'leaf', (w*.5+.004,w),(-thickness*.5,thickness*.5),(0.,h)
        else:
            yield 'leaf', (-thickness,0.),(0.,w*.5),(0.,h)
            yield 'leaf', (w,w+thickness),(0.,w*.5),(0.,h)
    elif row['closed']:
        yield 'leaf', (0.,w),(-thickness*.5,thickness*.5),(0.,h)
    elif row.get('hinge_at_end',False):
        yield 'leaf', (w,w+thickness),(0.,w),(0.,h)
    else:
        yield 'leaf', (-thickness,0.),(0.,w),(0.,h)


def add_architecture(parts, row, base, styles):
    """Emit the frame, small inferred reveals and actual visible leaves."""
    from .mesh import Part, box
    x,y,dx,dy,_ = frame_for(row)
    z0 = row['base_m']-base
    for slot,(left,right),(outward,inward),(bottom,top) in boxes(row):
        scratch = Part('')
        box(scratch,left,outward,bottom,right,inward,top,bottom=True)
        material = styles[slot]
        part = parts.setdefault(material, Part(material))
        part.positions.extend((x+dx*u-dy*v,y+dy*u+dx*v,z0+w) for u,v,w in scratch.positions)
        part.uvs.extend(scratch.uvs)
        part.ao.extend(scratch.ao)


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
    lo, hi = (-depth, depth) if isinstance(depth, (float, int)) else depth
    return ((0, 0., True), (0, width, False), (1, lo, True),
            (1, hi, False), (2, 1e-6, True), (2, height, False))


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


def cut_exterior(parts, row, base, *, require_wall=True):
    """Subtract a registered opening from one LOD of a confirmed straight shell.

    Preserve each uncut triangle byte-for-byte. If a deeper unrelated feature
    obstructs the transition, don't cut either LOD or publish the proposed hole.
    """
    from .mesh import Part
    x, y, dx, dy, width = frame_for(row)
    z0, height = row['base_m'] - base, row['height_m']
    lo,hi = row.get('reveal_m', (-.12,.12))
    depth = row.get('shell_setback_m', 0.)
    shell = _planes(width, height, (lo,hi))
    corridor = shell if 'reveal_m' in row else _planes(width, height, (lo-.18,hi+.18))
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
            if any(v[1] < lo - 1e-7 or v[1] > hi + 1e-7 for v in near):
                return None
            centre_plane = _clip(_clip(near, 0, width*.5-.015, True), 0, width*.5+.015, False)
            saw_wall |= any(abs(p[1]-depth) < .015 for p in centre_plane)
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
    return fragments if saw_wall or not require_wall else None


def _component_world(part, placement):
    from .mesh import Part
    sine, cosine = math.sin(placement.yaw), math.cos(placement.yaw)
    return Part(part.material, [
        (placement.x+cosine*x-sine*y, placement.y+sine*x+cosine*y, placement.z+z)
        for x, y, z in part.positions
    ], part.uvs, part.ao)


def component_blocks(parts, placement, row, base):
    """Do not remove an independent canopy, sign, or equipment assembly."""
    _, _, _, _, width = frame_for(row)
    lo,hi = row.get('reveal_m',(-.12,.12))
    depth = (lo,hi) if 'reveal_m' in row else (lo-.18,hi+.18)
    planes = _planes(width, row['height_m'], depth)
    for _, part in parts:
        if not part.positions:
            continue
        vertices = _parts_at(_component_world(part, placement), row, base)
        if any(_has_area(_inside(vertices[i:i + 3], planes)) for i in range(0, len(vertices), 3)):
            return True
    return False


def trim_facade(part, placement, row, base):
    """Clip only the overlapping fragments of an ordinary generated facade bay."""
    from .mesh import Part
    if not component_blocks(((part.material, part),), placement, row, base):
        return part
    world = _component_world(part, placement)
    clipped = cut_exterior({part.material: world}, row, base, require_wall=False)
    if clipped is None:
        return None
    keep = clipped[part.material]
    sine, cosine = math.sin(placement.yaw), math.cos(placement.yaw)
    return Part(part.material, [
        (cosine*(x-placement.x)+sine*(y-placement.y),
         -sine*(x-placement.x)+cosine*(y-placement.y), z-placement.z)
        for x,y,z in keep.positions
    ], keep.uvs, keep.ao)
