"""Terrain- and structure-authored physical support, independent of draw meshes.

A material name, call to ground.tiles(), LOD or the presence of some streamed
landscape geometry is not evidence that a foot can stand there. The ordinary
heightfield is partitioned on the FINAL binary XY grid and uses one Z function
per shared grid vertex. True structural discontinuities may share XY but have
two different physical heights. No deduced stairs, gap filling or z-tolerance.
"""
from __future__ import annotations

from collections import defaultdict
from math import ceil, floor, isfinite
import numpy as np
from shapely import STRtree, constrained_delaunay_triangles, get_parts, prepare, set_precision, union_all
from shapely.geometry import LineString, Point, Polygon, box
from shapely.ops import nearest_points, polygonize

from .pack import Instance, Mesh, PHYSICAL_SUPPORT_ONLY
from .terrain_physics import terrain_support

FORMAT = 'heightfield-walk/1'
TILE = 256.             # independent of the visual mesh/cache grid
STEP = 1/128.           # binary-exact across cells: ±3.907 mm per ordinate


def _polys(g):
    if g.is_empty:
        return
    if g.geom_type=='Polygon':
        if g.area>0:yield g
    elif g.geom_type in ('MultiPolygon','GeometryCollection'):
        for p in get_parts(g):yield from _polys(p)


def _elev(p,x,y):
    ox,oy,oz,sx,sy=p
    return oz+(x-ox)*sx+(y-oy)*sy


def plane_triangle(pts):
    q=np.array(pts,dtype=float)
    p=q[1]-q[0];r=q[2]-q[0];n=np.cross(p,r)
    if not np.isfinite(q).all() or abs(n[2])<1e-10:
        raise ValueError('structural deck needs a nondegenerate projected face')
    return Polygon(q[:,:2]),(*q[0],-n[0]/n[2],-n[1]/n[2])


def occupied_footprints(records,footprints,masses,apertures,context=()):
    """Only authored at-grade solids; preserve polygon holes/open portal spans.

    A bridge span or free space under a raised gate is not a shed on the floor.
    Occupied non-ground forms are not projected down. Where wall & floor
    apertures were independently resolved, preserve their *registered clear
    reveal*; don't invent depth from a point or slide a registered entrance.
    """
    def reveal_for(rec):
        if not rec.get('entrance') or rec.get('closed') or rec.get('level') not in (0,1):
            return None
        if not rec.get('reveal_m'):return None
        from .doors import frame_for
        a,b,dx,dy,w=frame_for(rec)
        if not w or rec['reveal_m']<=0:return None
        # Positive local normal is inward; only the measured/registered reveal.
        depth=float(rec['reveal_m'])
        xy=lambda s,d:(a+dx*s-dy*d,b+dy*s+dx*d)
        return Polygon([xy(0.,0.),xy(w,0.),xy(w,depth),xy(0.,depth)])
    portals=defaultdict(list)
    for row in apertures:
        if (g:=reveal_for(row)) is not None:
            portals[row['building']].append(g)
    blocks=[]
    for bid,f in records.items():
        forms=masses.get(bid,())
        if bid in masses:
            solid=union_all([poly for poly,base,top in forms if base<=.000001 and top>0.])
        elif float(f['properties'].get('min_height_m',0.) or 0.)>0:
            continue
        else:
            solid=footprints[bid]
        if portals[bid]:solid=solid.difference(union_all(portals[bid]))
        blocks.extend(_polys(solid))
    blocks.extend(context)
    return union_all(blocks)


def _surface(domain,facets,wet,blocked,overrides):
    # Facets are the sole ordinary grade source. A disclosed but unsupported
    # interior is not filled just because it lies in the bounding rectangle.
    facets=list(facets)
    polys=[p for p,_ in facets]
    planes=[v for _,v in facets]
    if not facets or domain.is_empty:return
    for p,h in facets:
        if not p.is_valid or len(h)!=5 or not all(isfinite(v) for v in h):
            raise ValueError('invalid authored support facet')
    at=STRtree(polys)
    void=union_all([wet,blocked])
    override_polys=[];override_planes=[]
    for kind,rec in overrides:
        if kind not in ('entry','bridge'):raise ValueError('invalid structural support role')
        # A bridge can span registered water; a threshold cannot turn it dry.
        clip=domain.difference(blocked)
        if kind!='bridge':clip=clip.difference(wet)
        for f,h in rec['faces']:
            if len(h)!=5 or not all(isfinite(v) for v in h):raise ValueError('non-finite structural plane')
            for p in _polys(f.intersection(clip)):
                override_polys.append(p);override_planes.append(h)
    ot=STRtree(override_polys)
    # A snapped corner on neighbouring planes must be elevated at its single
    # *original* knot, not one extrapolated (and then rounded) height per side.
    # Comparing each source plane at the same pre-image preserves a real riser
    # yet prevents the cosmetic second step at a nosing -> level tread.
    nodes=defaultdict(set)
    raw_edges=[];snapped_edges=[]
    for poly in override_polys:
        for ring in (poly.exterior,*poly.interiors):
            for a,b in zip(ring.coords,ring.coords[1:]):
                if a==b:continue
                raw=LineString((a,b));snapped=set_precision(raw,STEP)
                if snapped.is_empty or not snapped.length:continue
                raw_edges.append(raw);snapped_edges.append(snapped)
                for pt in (a,b):
                    key=tuple(set_precision(Point(pt),STEP).coords[0])
                    nodes[key].add(tuple(pt))
    et=STRtree(snapped_edges)
    preimage={}
    def source_xy(x,y):
        key=(x,y)
        if key not in preimage:
            if knots:=nodes.get(key):
                preimage[key]=min(knots,key=lambda p:((p[0]-x)**2+(p[1]-y)**2,p))
            else:
                point=Point(key)
                on=et.query(point,predicate='intersects')
                candidates=[tuple(nearest_points(point,raw_edges[i])[1].coords[0]) for i in on]
                preimage[key]=min(candidates,key=lambda p:((p[0]-x)**2+(p[1]-y)**2,p),default=key)
        return preimage[key]
    footprints=union_all([p['hole'] for _,p in overrides])
    dry=domain.difference(void.union(footprints))
    prepare(dry)
    # Vertex XY/Z is keyed globally, not per tile or render material. An
    # intentional separate elevation is represented by its distinct Z key.
    z_cache={}
    def ordinary_z(x,y):
        key=(x,y)
        if key in z_cache:return z_cache[key]
        x,y=source_xy(x,y)
        pt=Point(x,y)
        hits=at.query(pt,predicate='intersects')
        if not len(hits):
            ix=at.nearest(pt)
            if polys[ix].distance(pt)>STEP*1.51:
                raise ValueError('encoded support vertex outside its source grade')
            hits=[ix]
        zz=[_elev(planes[k],x,y) for k in sorted(hits)]
        if max(zz)-min(zz)>1.e-4:
            raise ValueError('overlapping ordinary grade facets disagree in height')
        z_cache[key]=round(zz[0]/STEP)*STEP
        return z_cache[key]
    l,b,r,t=domain.bounds
    for i in range(floor(l/TILE),ceil(r/TILE)):
        for j in range(floor(b/TILE),ceil(t/TILE)):
            tile=box(i*TILE,j*TILE,(i+1)*TILE,(j+1)*TILE)
            if not domain.intersects(tile):continue
            hits=at.query(tile,predicate='intersects')
            fs=[polys[k] for k in sorted(hits) if polys[k].intersection(tile).area>1.e-10]
            if not fs:continue
            local=tile.intersection(dry)
            # Union before precision reduction: internal facet diagonals can
            # change heights but can never create a slit in the final domain.
            supported=union_all(fs,grid_size=1e-8).intersection(local)
            land=set_precision(supported,STEP)
            prepare(land)
            structures=[]
            for k in sorted(ot.query(tile,predicate='intersects')):
                p=set_precision(override_polys[k].intersection(tile),STEP)
                if not p.is_empty and p.area:
                    structures.append((p,override_planes[k],k))
            features=[land.boundary,*(p.boundary for p,_,_ in structures)]
            for p in fs:
                e=p.boundary.intersection(tile)
                # No ordinary TIN diagonals inside a physical replacement:
                # the structure itself is the only source of subdivision.
                if structures:
                    e=e.intersection(land)
                if not e.is_empty:features.append(e)
            # Polygonize the final noded graph, NOT independent terrain meshes
            # per material or per facet. The stream contains one copy of each
            # physical location per patch and uses shared vertex indices.
            net=union_all(features,grid_size=STEP)
            positions=[]
            for cell in polygonize(net):
                q=cell.representative_point()
                explicit=[(h,k) for g,h,k in structures if g.covers(q)]
                if len(explicit)>1:raise ValueError('overlapping structural support faces')
                if not explicit and not land.covers(q):continue
                if not explicit:
                    source=at.query(q,predicate='intersects')
                    if len(source)>1:
                        vals=[_elev(planes[k],q.x,q.y) for k in source]
                        if max(vals)-min(vals)>1e-4:
                            raise ValueError('overlapping ordinary grade facets disagree in height')
                for tri in get_parts(constrained_delaunay_triangles(cell)):
                    xy=tri.exterior.coords[:3]
                    if not tri.exterior.is_ccw:xy=xy[::-1]
                    for x,y in xy:
                        z=round(_elev(explicit[0][0],*source_xy(x,y))/STEP)*STEP if explicit else ordinary_z(x,y)
                        positions.append((x,y,z))
            if not positions:continue
            pos=np.asarray(positions)
            ox,oy=(i+.5)*TILE,(j+.5)*TILE
            oz=round((float(pos[:,2].min())+float(pos[:,2].max()))/2.)
            center=(ox,oy,float(oz));relative=pos-center
            if np.abs(relative).max()/STEP>32767:
                raise ValueError('physical cell exceeds vertical quantization capacity')
            m=Mesh(0,relative,np.tile([0.,0.,1.],(len(pos),1)),np.zeros((len(pos),2)),
                   np.ones(len(pos)),position_step_m=STEP)
            yield center,m


def append_support(eager,palette_count,*,terrain,area,authored_flat,water,records,footprints,masses,
                   apertures,entries,bases,bridges,context=(),authored_water=()):
    domain,facets,wet=terrain_support(terrain,area,water,authored_flat=authored_flat,authored_water=authored_water)
    blocked=occupied_footprints(records,footprints,masses,apertures,context)
    refs=[('entry',entry.support_profile(bases[entry.owner])) for entry in entries.values()]
    refs.extend(('bridge',v) for v in bridges)
    start=len(eager.meshes)
    for xyz,mesh in _surface(domain,facets,wet,blocked,refs):
        eager.instances.append(Instance(palette_count+len(eager.meshes),*xyz,flags=PHYSICAL_SUPPORT_ONLY))
        eager.meshes.append(mesh)
    if len(eager.meshes)==start:raise ValueError('declared physical support has no usable eager faces')
    return {'format':FORMAT}
