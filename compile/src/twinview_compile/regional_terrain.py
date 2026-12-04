"""A regional heightfield's explicit, disjoint join with the finer authored TIN.

Coordinates are scene-local horizontal metres. The grid stores *absolute*
orthometric height, increasing north by row. The core's datum, hydraulic
levels and all its finished grade constraints win unchanged inside its box.
The renderer consumes ordinary tiled mesh instances, not a second ground plane.
"""
from collections import Counter, defaultdict
from dataclasses import dataclass
from functools import lru_cache
import hashlib
import json
import math
from pathlib import Path

import numpy as np
import shapely
from shapely import constrained_delaunay_triangles, get_parts, union_all
from shapely.geometry import LineString, Point, Polygon, box

from .terrain import DrapedPart, Facet

MAX_CELLS = 4_194_304


@dataclass
class Field:
    spec: dict
    values: np.ndarray
    x0: int
    y0: int
    step: int
    bounds: tuple

    @classmethod
    def load(cls, index, *, origin_m, vertical_origin_m, horizontal_crs):
        spec = json.loads(Path(index).read_bytes())
        if spec.get('format') != 'regional-heightfield/1':
            raise ValueError('unknown regional heightfield')
        if (spec['horizontal_crs'] != horizontal_crs or list(origin_m) != spec['projected_origin_m']
                or vertical_origin_m != spec['vertical_origin_m']):
            raise ValueError('regional heightfield and scene must have identical origins and CRS')
        h,w = spec['size']
        if not all(type(n) is int and n>=2 for n in (h,w)) or h*w>MAX_CELLS:
            raise ValueError('invalid regional grid dimensions')
        name = spec['grid_file']
        if not name or name in ('.','..') or '/' in name or '\\' in name:
            raise ValueError('grid must be a sibling of its descriptor')
        data = Path(index).with_name(name).read_bytes()
        if len(data)!=2*h*w or hashlib.sha256(data).hexdigest()!=spec['sha256']:
            raise ValueError('regional grid byte length or checksum mismatch')
        samples = np.frombuffer(data,dtype='<i2').reshape(h,w)
        if (samples == -32768).any() or not 0<spec['unit_m']<=1:
            raise ValueError('void or invalid scale in regional DEM')
        step=spec['step_m']; x0,y0=spec['origin_xy_m']; tile=spec['tile_m']
        if (not all(type(n) is int for n in (x0,y0,step,tile,spec['mesh_tile_m']))
                or not 0<step<=tile or tile%step or spec['mesh_tile_m']%tile
                or spec['mesh_tile_m']<tile or not math.isfinite(spec['collar_m']) or spec['collar_m']<step):
            raise ValueError('invalid regional tile dimensions or collar')
        x1,y1=x0+(w-1)*step,y0+(h-1)*step
        l,b,r,t = spec['core_xyxy_m']
        if (not (x0<l<r<x1 and y0<b<t<y1) or
                any(type(n) is not int or n%tile for n in (x0,y0,x1,y1,l,b,r,t))):
            raise ValueError('regional bounds and protected core must follow tile edges')
        lod=spec['lod']
        reaches=[e['through_m'] for e in lod]
        strides=[e['step_m'] for e in lod]
        if (not lod or reaches[-1] is not None or any(type(d) is not int or d<=0 for d in reaches[:-1])
                or reaches[:-1]!=sorted(set(reaches[:-1])) or strides!=sorted(set(strides))
                or any(type(s) is not int or s<step or s%step or tile%s for s in strides)
                or any(b%a for a,b in zip(strides,strides[1:]))):
            raise ValueError('regional LODs must be nested, increasing tile divisors')
        z=samples.astype(float)*spec['unit_m']-vertical_origin_m
        return cls(spec,z,x0,y0,step,(x0,y0,x1,y1))

    def height(self, x, y):
        col,row=(x-self.x0)/self.step,(y-self.y0)/self.step
        h,w=self.values.shape
        if not (0<=row<=h-1 and 0<=col<=w-1):
            raise ValueError('point outside regional grid')
        i,j=min(int(col),w-2),min(int(row),h-2)
        u,v=col-i,row-j
        z=self.values
        return (1-v)*((1-u)*z[j,i]+u*z[j,i+1])+v*((1-u)*z[j+1,i]+u*z[j+1,i+1])

    def tile_layout(self):
        tile=self.spec['tile_m']
        l,b,r,t=self.spec['core_xyxy_m']
        x0,y0,x1,y1=self.bounds
        runs=self.spec.get('tile_rows')
        active=None
        if runs is not None:
            active=set()
            for j,i,k in runs:
                if not (all(type(v) is int for v in (i,j,k)) and
                        x0//tile<=i<=k<x1//tile and y0//tile<=j<y1//tile):
                    raise ValueError('invalid visibility tile run')
                for ix in range(i,k+1):
                    if (ix,j) in active: raise ValueError('repeated visibility tile')
                    active.add((ix,j))
            if not all((i,j) in active for i in range(l//tile,r//tile) for j in range(b//tile,t//tile)):
                raise ValueError('visibility domain does not contain the working core')
        out={}
        for i in range(x0//tile,x1//tile):
            for j in range(y0//tile,y1//tile):
                x,y=(i+.5)*tile,(j+.5)*tile
                d=math.hypot(max(0,l-x,x-r),max(0,b-y,y-t))
                if d and (active is None or (i,j) in active):
                    out[i,j]=next(v['step_m'] for v in self.spec['lod'] if v['through_m'] is None or d<=v['through_m'])
        return out


def triangle(a,b,c,at):
    x,y=a; bx,by=b[0]-x,b[1]-y; cx,cy=c[0]-x,c[1]-y
    det=bx*cy-by*cx
    if abs(det)<1e-10:
        raise ValueError('degenerate regional terrain triangle')
    if det<0:
        return triangle(a,c,b,at)
    z=at(x,y); bz=at(*b)-z; cz=at(*c)-z
    return Facet(Polygon([a,b,c]), (x,y,z), (bz*cy-by*cz)/det, (bx*cz-bz*cx)/det, (a,b,c))


def _core_facets(terrain, core):
    for f in terrain.facets_on(core):
        if core.covers(f.polygon):
            yield f
            continue
        for poly in get_parts(f.polygon.intersection(core)):
            if poly.geom_type!='Polygon' or poly.area<1e-8:
                continue
            for tri in constrained_delaunay_triangles(poly).geoms:
                if tri.area>1e-9:
                    yield triangle(*tri.exterior.coords[:3],f.height)


@dataclass
class Region:
    field: Field
    tiles: dict
    faces: list
    core: object

    def report(self):
        s=self.field.spec
        return {'format':s['format'],'xy_bounds_m':list(self.field.bounds),'core_xyxy_m':s['core_xyxy_m'],
                'source_step_m':self.field.step,'tile_m':s['tile_m'],
                'render_tile_m':s['mesh_tile_m'],'lod_tiles':dict(sorted(Counter(self.tiles.values()).items())),
                'outer_triangles':len(self.faces),'protected_grade_m2':self.protected.area,'visibility':s.get('visibility'),'source':s['source']}


def inner_grades(terrain,field,core,footprint):
    """Keep the calibrated area, not the rectangle that merely surrounds it.

    Use every native-grid cell touched by positive support evidence. Nodes on
    its boundary and all intersections with old facets keep their old height.
    Everything beyond one source cell is sampled from the authentic DSM.
    """
    step=field.step
    l,b,r,t=field.spec['core_xyxy_m']
    if footprint.is_empty or not core.covers(footprint):
        raise ValueError('inner evidence footprint must be inside the working tile envelope')
    old={}
    for i in range(l,r,step):
        for j in range(b,t,step):
            cell=box(i,j,i+step,j+step)
            if footprint.intersects(cell):
                old[i,j]=cell
    support=union_all(list(old.values()))
    kept=list(_core_facets(terrain,support))
    @lru_cache(None)
    def grade(x,y):
        d=support.distance(Point(x,y))
        if d<1.e-7:
            return terrain.ground(x,y)
        if d>=step:
            return field.height(x,y)
        a=d/step; a*=a*(3.-2.*a)
        return (1-a)*terrain.ground(x,y)+a*field.height(x,y)
    for x in range(l,r,step):
        for y in range(b,t,step):
            if (x,y) in old: continue
            n=step; a,v,c,d=(x,y),(x+n,y),(x+n,y+n),(x,y+n)
            ring=[a]
            for left,right,adj in ((a,v,(x,y-n)),(v,c,(x+n,y)),(c,d,(x,y+n)),(d,a,(x-n,y))):
                if adj in old:
                    ring.extend(p for p in terrain.edge_points(LineString([left,right])) if
                                math.dist(left,p)>1.e-7 and math.dist(right,p)>1.e-7)
                ring.append(right)
            if len(ring)==5:
                kept.extend((triangle(a,v,c,grade),triangle(a,c,d,grade)))
            else:
                mid=(x+n/2,y+n/2)
                kept.extend(triangle(mid,u,vv,grade) for u,vv in zip(ring,ring[1:]))
    return kept,support,grade

def extend(terrain, field, *, footprint=None):
    """Trim only the old outer fringe, then install one stitched facet index."""
    spec=field.spec
    l,b,r,t=spec['core_xyxy_m']; core=box(l,b,r,t); tile=spec['tile_m']
    if not terrain.active or not terrain.domain.covers(core) or terrain.origin_m != spec['vertical_origin_m']:
        raise ValueError('protected regional core is not covered by established terrain')
    if terrain.datum_info.get('crs', spec['vertical_crs']) != spec['vertical_crs']:
        raise ValueError('regional vertical CRS mismatch')
    if any(not core.covers(w.visible) for w in terrain.waters if w.visible is not None):
        raise ValueError('regional core must retain all prepared water controls')
    layout=field.tile_layout()
    seams={}
    if footprint is not None:
        kept,protected,height=inner_grades(terrain,field,core,footprint)
    else:
        kept=list(_core_facets(terrain,core)); protected=core
        @lru_cache(None)
        def height(x,y):
            cx=min(max(l,x),r); cy=min(max(b,y),t)
            d=math.hypot(cx-x,cy-y)
            if not d: return terrain.ground(cx,cy)
            if d>=spec['collar_m']: return field.height(x,y)
            a=d/spec['collar_m']; a=a*a*(3-2*a)
            return (1-a)*terrain.ground(cx,cy)+a*field.height(x,y)
        for i in range(l//tile,r//tile):
            for y in (b,t):
                a=(i*tile,y); c=((i+1)*tile,y)
                seams['h',a]=[q[0] for q in terrain.edge_points(LineString([a,c]))]
        for j in range(b//tile,t//tile):
            for x in (l,r):
                a=(x,j*tile); c=(x,(j+1)*tile)
                seams['v',a]=[q[1] for q in terrain.edge_points(LineString([a,c]))]
    faces=[]
    for (i,j),stride in sorted(layout.items()):
        x0,y0=i*tile,j*tile
        edges=[]
        for axis,key,adj in [('h',(x0,y0),(i,j-1)),('v',(x0+tile,y0),(i+1,j)),
                             ('h',(x0,y0+tile),(i,j+1)),('v',(x0,y0),(i-1,j))]:
            v=key[0] if axis=='h' else key[1]; st=min(stride,layout.get(adj,stride))
            edges.append(sorted(set(seams.get((axis,key),()) ) | set(range(v,v+tile+1,st))))
        for x in range(x0,x0+tile,stride):
            for y in range(y0,y0+tile,stride):
                h=stride
                a,b0,c,d=(x,y),(x+h,y),(x+h,y+h),(x,y+h)
                extra=lambda values,start:[v for v in values if start+1e-7<v<start+h-1e-7]
                e0=extra(edges[0],x) if y==y0 else ()
                e1=extra(edges[1],y) if x+h==x0+tile else ()
                e2=extra(edges[2],x) if y+h==y0+tile else ()
                e3=extra(edges[3],y) if x==x0 else ()
                if not (e0 or e1 or e2 or e3):
                    faces.append(triangle(a,b0,c,height)); faces.append(triangle(a,c,d,height))
                else:
                    ring=[a,*[(v,y) for v in e0],b0,*[(x+h,v) for v in e1],c,
                          *[(v,y+h) for v in reversed(e2)],d,*[(x,v) for v in reversed(e3)],a]
                    centre=(x+h/2,y+h/2)
                    faces.extend(triangle(centre,p,q,height) for p,q in zip(ring,ring[1:]))
    terrain._replace(kept+faces)
    terrain.domain=(union_all([core]+[box(i*tile,j*tile,(i+1)*tile,(j+1)*tile)
                    for i,j in layout]) if 'tile_rows' in spec else box(*field.bounds))
    terrain._outline=terrain.domain.boundary
    terrain.region=Region(field,layout,faces,core)
    terrain.region.protected=protected
    return terrain.region


def tie_regional_water(terrain, partition, *, protected=()):
    """Tie confirmed dry shore to its authored level on the same terrain TIN.

    Existing near terrain is already tied; don't touch it. Where differently
    levelled wet sources meet, preserve the explicit unknown void; no collar
    assigns its height. Operating on all influencing original facets as one
    subset avoids rebuilding the entire regional scene for each local shore.
    """
    from .terrain import GradeTie,Terrain
    from .regional_water import polygonal
    bank_guard=union_all(protected)
    near=union_all([w.polygon for w in terrain.waters])
    jobs=[]
    for z,by_level in sorted(partition.by_level.items()):
        for p in get_parts(by_level.difference(near)):
            if p.geom_type!='Polygon' or p.area<1.e-5: continue
            width=min(25.,max(4.,p.area**.5*.28))
            # The legacy natural shoreline has a 0.65 m flat dry lip, then a
            # smooth finite collar. Do not flatten a street or assign either
            # competing level in a disputed wet/wet boundary.
            # Subtracting this level back out of a large GEOS union can
            # leave effectively zero-width copies of its own edge; buffering
            # those creates an invented competing bank. Union other actual
            # source-level geometries explicitly, before applying any buffer.
            occupied=union_all([other for level,other in partition.by_level.items()
                                if level!=z]+[partition.uncertain,near,bank_guard])
            core=polygonal(p.buffer(.65,quad_segs=2).difference(occupied))
            # Distinct contours may touch across a thin dry slit. Neither
            # water can own the other's lip, regardless of feature order.
            other_lips=polygonal(occupied.buffer(.65,quad_segs=2).difference(occupied))
            core=polygonal(core.difference(other_lips))
            if not core.is_empty: jobs.append((z,width,core,occupied))
    if not jobs: return
    zone=union_all([core.buffer(width*1.1+3) for _,width,core,_ in jobs])
    touched=set(map(int,terrain._index.query(zone,predicate='intersects')))
    local=Terrain();local.active=True;local.origin_m=terrain.origin_m
    local.domain=terrain.domain;local._outline=terrain.domain.boundary
    local._replace([terrain.facets[i] for i in sorted(touched)])
    # Reserve *all* positive flat lips before blending any neighbouring
    # grade. Sorting by level is deterministic, never a hydraulic priority.
    # Otherwise a later 25 m collar can raise a previously level shore.
    for i,(z,width,core,occupied) in enumerate(jobs):
        fixed=union_all([occupied]+[s for k,(_,_,s,_) in enumerate(jobs) if i!=k])
        local.constrain(GradeTie(core,z,width),fixed)
    terrain._replace([f for i,f in enumerate(terrain.facets) if i not in touched]+local.facets)
    terrain.region.water=partition


def _covered(positions):
    """Actual existing emitted triangle footprints, not a second approximation."""
    geometries=[]
    for xyz in positions:
        a=np.asarray(xyz,dtype=float).reshape(-1,3,3)[:,:,:2]
        if not len(a):
            continue
        u,v=a[:,1]-a[:,0],a[:,2]-a[:,0]
        a=a[np.abs(u[:,0]*v[:,1]-u[:,1]*v[:,0])>1e-9]
        if len(a):
            geometries.append(union_all(shapely.polygons(a)))
    return union_all(geometries)


def context_meshes(terrain, soup, material, *, water_material='water', reserved_surfaces=(), emitted_ground=None):
    """One fill per missing region, containing no overlapping campus base faces."""
    from .ground import TILE_M
    region=terrain.region
    l,b,r,t=region.field.spec['core_xyxy_m']
    tile=region.field.spec['mesh_tile_m']
    if any(v%TILE_M for v in (l,b,r,t)):
        raise ValueError('protected core must align with ground compiler tile edges')
    from .mesh import Part, flat
    wet = getattr(region,'water',None)
    reserved=union_all(list(reserved_surfaces)+([wet.wet] if wet is not None else []))
    outer_reserved=reserved.difference(region.core) if not reserved.is_empty else reserved
    parts={}
    water_parts={}
    def part_for(x,y):
        key=math.floor(x/tile),math.floor(y/tile)
        if key not in parts:
            parts[key]=DrapedPart(material,terrain)
        return parts[key]
    for i in range(int(l//TILE_M),int(r//TILE_M)):
        for j in range(int(b//TILE_M),int(t//TILE_M)):
            patch=box(i*TILE_M,j*TILE_M,(i+1)*TILE_M,(j+1)*TILE_M)
            if emitted_ground is not None:
                occupied = emitted_ground.get((i,j),())
            else:
                occupied = (p.arrays()[0] for p in soup.get((i,j),{}).values())
            patch=patch.difference(_covered(occupied))
            if not reserved.is_empty:
                patch=patch.difference(reserved)
            dest=part_for((i+.5)*TILE_M,(j+.5)*TILE_M)
            for p in get_parts(patch):
                if p.geom_type=='Polygon' and p.area>1e-7:
                    terrain.drape(dest,p)
    for f in region.faces:
        a,b,c=f.points
        part=part_for((a[0]+b[0]+c[0])/3,(a[1]+b[1]+c[1])/3)
        if outer_reserved.is_empty or not f.polygon.intersects(outer_reserved):
            part.tri(*[(*p,f.height(*p)) for p in f.points],*f.points)
            continue
        for geom in get_parts(f.polygon.difference(outer_reserved)):
            if geom.geom_type != 'Polygon' or geom.area <= 1.e-7:
                continue
            for tri in constrained_delaunay_triangles(geom).geoms:
                points=tuple(tri.exterior.coords)[:3]
                part.tri(*[(*p,f.height(*p)) for p in points],*points)
    if wet is not None:
        near=union_all([w.visible for w in terrain.waters if w.visible is not None])
        for level,geom in sorted(wet.by_level.items()):
            additions=geom.difference(near).difference(union_all(reserved_surfaces))
            if additions.is_empty: continue
            x0,y0,x1,y1=additions.bounds
            for i in range(math.floor(x0/tile),math.ceil(x1/tile)):
                for j in range(math.floor(y0/tile),math.ceil(y1/tile)):
                    inside=additions.intersection(box(i*tile,j*tile,(i+1)*tile,(j+1)*tile))
                    for p in get_parts(inside):
                        if p.geom_type=='Polygon' and p.area>1.e-7:
                            flat(water_parts.setdefault((i,j),Part(water_material)),p,level)
    for (i,j),p in sorted(water_parts.items()):
        if len(p):
            yield ((i+.5)*tile,(j+.5)*tile,0.),p
    for (i,j),p in sorted(parts.items()):
        if len(p):
            yield ((i+.5)*tile,(j+.5)*tile,0.),p
