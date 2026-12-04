"""Terrain-following, non-overlapping road and walk ribbons in projected metres.

Centreline geometry is read only from supplied author features. A profile is
a material, full width and *additional* camber relative to the common ground.
It is not a second elevation datum, a surveyed grade, or a routing graph.
"""
from __future__ import annotations

from dataclasses import dataclass
from math import hypot, isfinite

from shapely import STRtree, get_parts, line_merge, prepare, union_all
from shapely.geometry import GeometryCollection, LineString, Point, box, shape
from shapely.ops import polygonize, substring

from .mesh import Part, flat


def _polygons(geometry):
    for g in get_parts(geometry):
        if g.geom_type == 'Polygon' and g.area > 1e-8:
            yield g
        elif g.geom_type == 'MultiPolygon':
            yield from _polygons(g)


def _lines(geometry):
    for g in get_parts(geometry):
        if g.geom_type == 'LineString' and g.length > 1e-7:
            yield g
        elif g.geom_type == 'MultiLineString':
            yield from _lines(g)


@dataclass(frozen=True)
class Profile:
    kind: str
    material: str
    width_m: float
    crossfall: float
    family: str
    order: int

    @classmethod
    def read(cls, kind, rule, properties):
        # An actual tagged or surveyed width overrides a class inference.
        w = float(properties.get('width_m', rule['width_m']))
        s = float(properties.get('crossfall', rule.get('crossfall', 0.)))
        family = rule.get('family', 'walkway')
        if (not isfinite(w) or w <= 0 or not isfinite(s) or not 0 <= s <= .12
                or family not in ('carriageway', 'walkway')):
            raise ValueError(f'invalid road cross section: {kind}')
        return cls(kind, rule['material'], w, s, family, int(rule.get('priority', 0)))


@dataclass
class _Band:
    profile: Profile
    domain: object
    rails: tuple


def _extend(line, delta):
    """Continue both centreline ends through a flat cap or a local junction.

    Only triangulation uses the continuation. It does not grow the road
    footprint, move a mapped centreline, or add routing edges.
    """
    if line.is_ring:
        return line
    # Add the two cap-to-crown transitions even for an otherwise perfectly
    # straight two-vertex street. Both terminal faces have zero edge lift.
    cap = min(delta/1.1, line.length/2.)
    cuts = sorted({0., cap, line.length-cap, line.length})
    pts = []
    for a,b in zip(cuts,cuts[1:]):
        seg = substring(line,a,b)
        pp = list(seg.coords)
        pts.extend(pp if not pts else pp[1:])
    def outer(a,b):
        dx,dy = a[0]-b[0],a[1]-b[1]
        d = hypot(dx,dy)
        return a if not d else (a[0]+delta*dx/d, a[1]+delta*dy/d)
    return LineString([outer(pts[0],pts[1]), *pts, outer(pts[-1],pts[-2])])


class RoadLayout:
    """Plan ownership, cross-profile sampler and tiles from the same bands."""
    def __init__(self, bands, supports, obstacles):
        self.bands = tuple(bands)
        self._supports = tuple(supports)
        self._source_tree = STRtree([v[0] for v in supports])
        self._radius = max((p.width_m*.5 for _,p in supports), default=0.)
        self._slope = max((p.crossfall for _,p in supports), default=0.)
        self._obstacles = obstacles
        self._refresh()

    def _refresh(self):
        # Remove shared class boundaries before asking for an edge distance.
        self.carriageway = union_all([b.domain for b in self.bands if b.profile.family == 'carriageway'])
        self.walkway = union_all([b.domain for b in self.bands if b.profile.family == 'walkway'])
        self.footprint = self.carriageway.union(self.walkway)
        prepare(self.footprint)
        # Index short pieces, not the bounding box of a whole ring/road system.
        rim = []
        for p in _polygons(self.footprint):
            for ring in (p.exterior, *p.interiors):
                coords = list(ring.coords)
                for i in range(0,len(coords)-1,12):
                    rim.append(LineString(coords[i:i+13]))
        self._rims = rim
        self._rim_tree = STRtree(rim)
        self._sample_cache = {}

    def exclude_walk(self, physical_paving):
        if physical_paving is not None and not physical_paving.is_empty:
            for b in self.bands:
                if b.profile.family == 'walkway':
                    b.domain = b.domain.difference(physical_paving)
            self._refresh()
        return self

    def surface_offset(self, x, y):
        """Additional height above dry terrain, with zero lift on exterior edges.

        The maximum of intersecting camber profiles produces continuous shared
        junctions. Limit it near a clipped edge to prevent a new vertical lip.
        No sidewalk is inferred from a missing sidewalk tag.
        """
        k = (float(x),float(y))
        if k in self._sample_cache:
            return self._sample_cache[k]
        v = 0.
        pt = Point(x,y)
        if self._slope and self.footprint.covers(pt):
            for i in self._source_tree.query(pt, predicate='dwithin', distance=self._radius):
                line, profile = self._supports[i]
                v = max(v, profile.crossfall*(profile.width_m*.5 - line.distance(pt)))
            if v:
                edge = self._rims[self._rim_tree.nearest(pt)].distance(pt)
                v = min(v, self._slope*edge)
        self._sample_cache[k] = v
        return v

    def _pieces(self):
        # Per component: a noded medial breakline prevents the two eaves of
        # a long straight ribbon from being triangulated as one flat quad.
        for band in self.bands:
            rail_tree = STRtree(band.rails)
            for border in _polygons(band.domain):
                hits = rail_tree.query(border,predicate='intersects')
                if not len(hits) or not band.profile.crossfall:
                    yield band.profile.material,border
                    continue
                lines = [border.boundary]
                for j in sorted(hits):
                    lines.extend(_lines(band.rails[j].intersection(border)))
                parts = polygonize(union_all(lines))
                for p in parts:
                    if p.area>1e-8 and border.covers(p.representative_point()):
                        yield band.profile.material,p

    def tiled(self, terrain, cell_m):
        """Tile by the existing grid, split every TIN face before adding crown."""
        by_cell = {}
        for mat, region in self._pieces():
            x0,y0,x1,y1 = region.bounds
            for i in range(int(x0//cell_m),int(x1//cell_m)+1):
                for j in range(int(y0//cell_m),int(y1//cell_m)+1):
                    cell = box(i*cell_m,j*cell_m,(i+1)*cell_m,(j+1)*cell_m)
                    for p in _polygons(region.intersection(cell)):
                        raw = Part(mat)
                        if terrain is not None and terrain.active:
                            terrain.drape(raw,p)
                        else:
                            flat(raw,p,0.)
                        if len(raw):
                            dest = by_cell.setdefault((i,j),{}).setdefault(mat,Part(mat))
                            dest.positions.extend((x,y,z+self.surface_offset(x,y)) for x,y,z in raw.positions)
                            dest.ao.extend(raw.ao)
                            dest.uvs.extend(raw.uvs)
        return by_cell


def plan_roads(layers, local, rules, area):
    """Construct the common road mask before plaza / vegetation ownership."""
    classes = rules.get('ways', {})
    groups = {}
    supports = []
    # Keep the ground beneath genuine elevated masses / open portals.
    exclusions = []
    for key in ('buildings','waters','sports'):
        for f in layers.get(key, ()):
            if key == 'buildings' and f['properties'].get('min_height_m',0) > 0:
                continue
            poly = local(shape(f['geometry']))
            if area.intersects(poly):
                exclusions.append(poly)
    obstacles = union_all(exclusions)
    permitted = area.difference(obstacles)
    for f in layers['ways']:
        p = f['properties']
        rule = classes.get(p['kind'])
        if not rule or p.get('render') is False:
            continue
        profile = Profile.read(p['kind'],rule,p)
        line = local(shape(f['geometry']))
        if not area.dwithin(line,profile.width_m*.5):
            continue
        for ls in _lines(line):
            groups.setdefault(profile,[]).append(ls)
            supports.append((ls,profile))
    owned = GeometryCollection()
    bands = []
    # Strongest role and width wins; ids never decide who covers a crossing.
    for profile, lines in sorted(groups.items(), key=lambda it: (
            it[0].family!='carriageway',-it[0].order,-it[0].width_m,it[0].material,it[0].kind)):
        merged = tuple(_lines(line_merge(union_all(lines))))
        radius = profile.width_m*.5
        plan = union_all([l.buffer(radius,cap_style='flat',join_style='mitre') for l in merged])
        plan = plan.intersection(permitted)
        patch = plan.difference(owned)
        if not patch.is_empty:
            bands.append(_Band(profile,patch,tuple(_extend(l,radius*1.1) for l in merged)))
            owned = owned.union(patch)
    return RoadLayout(bands,supports,obstacles)
