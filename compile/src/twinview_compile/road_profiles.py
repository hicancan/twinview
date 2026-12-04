"""Terrain-following, non-overlapping road and walk ribbons in projected metres.

Centreline geometry is read only from supplied author features. A profile is
a material, full width and *additional* camber relative to the common ground.
It is not a second elevation datum, a surveyed grade, or a routing graph.
"""
from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
from math import hypot, isfinite

from shapely import STRtree, constrained_delaunay_triangles, coverage_simplify, get_parts, line_merge, prepare, union_all
from shapely.geometry import GeometryCollection, LineString, Point, box, shape
from shapely.ops import polygonize, substring

from .mesh import Part, flat
from .terrain import DrapedPart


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


def _cap_stations(line, radius):
    """Retain the stations where the zero-lift rim reaches the full crown."""
    if line.is_ring:
        return line
    cap=min(radius,line.length/2.)
    cuts=sorted({0.,cap,line.length-cap,line.length})
    pts=[]
    for a,b in zip(cuts,cuts[1:]):
        pp=list(substring(line,a,b).coords)
        pts.extend(pp if not pts else pp[1:])
    return LineString(pts)


def _extend(line, delta):
    """Continue both centreline ends through a flat cap or a local junction.

    Only triangulation uses the continuation. It does not grow the road
    footprint, move a mapped centreline, or add routing edges.
    """
    if line.is_ring:
        return line
    pts = list(_cap_stations(line, delta/1.1).coords)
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
        self._triangles = None

    def exclude_walk(self, physical_paving):
        if physical_paving is not None and not physical_paving.is_empty:
            for b in self.bands:
                if b.profile.family == 'walkway':
                    b.domain = b.domain.difference(physical_paving)
            self._refresh()
        return self

    def _design_offset(self, x, y):
        """Additional design height, with zero lift on exterior edges.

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
        # Node every mask, shoulder transition and median *together*. A lower
        # class crossing can insert a vertex in the edge of a major road. If
        # the materials were triangulated independently it would be a T seam.
        domains = [b.domain for b in self.bands]
        tree = STRtree(domains)
        lines = [p.boundary for d in domains for p in _polygons(d)]
        for band in self.bands:
            if not band.profile.crossfall:
                continue
            rails = STRtree(band.rails)
            for poly in _polygons(band.domain):
                for i in sorted(rails.query(poly,predicate='intersects')):
                    lines.extend(_cap_stations(seg, band.profile.width_m*.5)
                                 for seg in _lines(band.rails[i].intersection(poly)))
        for p in polygonize(union_all(lines)):
            if p.area<=1e-8:
                continue
            hits = tree.query(p.representative_point(), predicate='within')
            if len(hits):
                yield self.bands[min(hits)].profile.material, p

    def _build_surface(self):
        if self._triangles is not None:
            return
        # One realised piecewise-affine relief for both rendering and queries.
        # The analytic, nonlinear profile is a design control, not a separate
        # runtime surface: subdivision at a terrain/tile seam can't change it.
        self._triangles, self._planes = [], []
        for mat, region in self._pieces():
            for poly in constrained_delaunay_triangles(region).geoms:
                if poly.area <= 1e-8:
                    continue
                a,b,c = poly.exterior.coords[:3]
                h,k,l = (self._design_offset(*p) for p in (a,b,c))
                ux,uy = b[0]-a[0],b[1]-a[1]
                vx,vy = c[0]-a[0],c[1]-a[1]
                det = ux*vy-vx*uy
                self._triangles.append(poly)
                self._planes.append((mat,a[0],a[1],h,((k-h)*vy-(l-h)*uy)/det,
                                     ((l-h)*ux-(k-h)*vx)/det))
        self._face_tree = STRtree(self._triangles)

    def surface_offset(self, x, y):
        """The exact piecewise-linear road lift (m) used by the packed faces."""
        self._build_surface()
        pt = Point(x,y)
        hits = self._face_tree.query(pt,predicate='intersects')
        if not len(hits):
            return 0.
        _,ax,ay,h,sx,sy = self._planes[min(hits)]
        return h+(x-ax)*sx+(y-ay)*sy

    def tiled(self, terrain, cell_m):
        """Tile by the existing grid, split every TIN face before adding crown."""
        self._build_surface()
        by_cell = {}
        normals = _RoadNormals(self,terrain)
        # A Delaunay diagonal is not a physical ridge. Dissolving equal
        # planes before the DEM split preserves the exact realised profile
        # while avoiding unnecessary vertices on coincident terrain planes.
        planes = defaultdict(list)
        records = {}
        for tri,record in zip(self._triangles,self._planes,strict=True):
            mat,ax,ay,h,sx,sy = record
            k=(mat,round(sx,12),round(sy,12),round(h-ax*sx-ay*sy,9))
            planes[k].append(tri)
            records[k]=record
        flat_patches = ((p,records[k]) for k,tris in planes.items()
                        for p in ([tris[0]] if len(tris)==1 else
                            _polygons(union_all(tris).simplify(1e-8,preserve_topology=True))))
        for region,(mat,ax,ay,h,sx,sy) in flat_patches:
            x0,y0,x1,y1 = region.bounds
            for i in range(int(x0//cell_m),int(x1//cell_m)+1):
                for j in range(int(y0//cell_m),int(y1//cell_m)+1):
                    cell = box(i*cell_m,j*cell_m,(i+1)*cell_m,(j+1)*cell_m)
                    slices = [region] if cell.covers(region) else _polygons(region.intersection(cell))
                    for p in slices:
                        raw = Part(mat)
                        if terrain is not None and terrain.active:
                            terrain.drape(raw,p)
                        else:
                            flat(raw,p,0.)
                        if len(raw):
                            dest = by_cell.setdefault((i,j),{}).setdefault(mat,DrapedPart(mat,normals))
                            dest.positions.extend((x,y,z+h+(x-ax)*sx+(y-ay)*sy) for x,y,z in raw.positions)
                            dest.ao.extend(raw.ao)
                            dest.uvs.extend(raw.uvs)
        return by_cell


class _RoadNormals:
    """Weld identical physical points, including points shared by two tiles."""
    def __init__(self, roads, terrain):
        self.roads, self.terrain, self.cache = roads,terrain,{}

    def normal(self,x,y):
        from math import sqrt
        key=round(x,7),round(y,7)
        if key not in self.cache:
            roads=self.roads
            pt=Point(x,y)
            hits=roads._face_tree.query(pt,predicate='intersects')
            if not len(hits):
                hits=[roads._face_tree.nearest(pt)]
            sx=sum(roads._planes[i][4] for i in hits)/len(hits)
            sy=sum(roads._planes[i][5] for i in hits)/len(hits)
            if self.terrain is not None and self.terrain.active:
                nx,ny,nz=self.terrain.normal(x,y)
                sx-=nx/nz
                sy-=ny/nz
            d=sqrt(1.+sx*sx+sy*sy)
            self.cache[key]=(-sx/d,-sy/d,1./d)
        return self.cache[key]


class _JoinedParts:
    """Retain the existing ground normals and the road crown normals in one draw."""
    def __init__(self, a, b):
        self.material, self.parts = a.material, (a,b)

    def __len__(self):
        return sum(map(len,self.parts))

    def arrays(self):
        import numpy as np
        return tuple(np.concatenate(both, axis=0)
                     for both in zip(*(part.arrays() for part in self.parts),strict=True))


def append_road_tiles(ground, road_tiles):
    for key, mats in road_tiles.items():
        dest=ground.setdefault(key,{})
        for mat, part in mats.items():
            dest[mat] = _JoinedParts(dest[mat],part) if mat in dest else part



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
    tolerance=float(rules.get('road_boundary_tolerance_m',0.))
    if not isfinite(tolerance) or not 0 <= tolerance <= .20:
        raise ValueError('road boundary delivery tolerance must be at most 20 cm')
    if tolerance and bands:
        # Simplify each *shared* edge once, never each material independently.
        # Reapply hard excludes after generalisation so a removed vertex cannot
        # put a ribbon back under an occupied footprint or over mapped water.
        geoms=[union_all(list(_polygons(b.domain))) for b in bands]
        reduced=coverage_simplify(geoms,tolerance,simplify_boundary=True)
        for band,geom in zip(bands,reduced,strict=True):
            band.domain=geom.intersection(permitted)
    return RoadLayout(bands,supports,obstacles)
