"""Audit the *encoded* projected walk topology, without reading a visual mesh.

Every two ordinary cells must share an entire XYZ edge, not just roughly agree.
Opposite-side Z values are reported, not welded away (real risers are allowed).
With an optional authored-support polygon WKB, also check missing/extra area
outside a bound for the final binary XY coordinate rounding.
"""
import argparse
from collections import Counter,defaultdict
import hashlib,json,math
from pathlib import Path
import sys
import numpy as np
import shapely as sh
from shapely.geometry import Polygon,LineString,MultiPoint,Point
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'compile'/'src'))
from twinview_compile.pack import PHYSICAL_SUPPORT_ONLY,load_pack,read_packed_section

def audit(folder,source_file=None):
    m,b=load_pack(folder)
    assert m['ground_support']=={'format':'heightfield-walk/1'}
    ms,verts,ix,inst=read_packed_section(b,m['eager'])
    selected=0;triangles=0;repeated=0;inverted=0;zero=0;overlap=0.
    isolated=[];step_edges=[];nonmanifold=0;nonmanifold_examples=[]
    projected=Counter();edges=defaultdict(Counter);input_vertices=0;domains=[];meshdig=hashlib.sha256()
    expected=sh.from_wkb(source_file.read_bytes()) if source_file else None
    for tx,ty,tz,qx,qy,qz,qw,k,bi,ri,flags,_ in inst:
        if not flags & PHYSICAL_SUPPORT_ONLY:continue
        assert (flags,qx,qy,qz,qw,bi,ri)==(4,0,0,0,32767,65535,65535)
        off,n,idx,nx,scale,mat,pflag=ms[k-m['palette']['count']]
        assert pflag==0 and scale==1/128
        xyz=verts['p'][off:off+n].astype(np.int64)+np.asarray([tx*128,ty*128,tz*128],np.int64)
        tri=xyz[ix[idx:idx+nx].reshape(-1,3)]
        meshdig.update(xyz.astype('<i8').tobytes());meshdig.update(ix[idx:idx+nx].tobytes())
        input_vertices+=n
        delta0=tri[:,1,:2]-tri[:,0,:2];delta1=tri[:,2,:2]-tri[:,0,:2]
        area2=delta0[:,0]*delta1[:,1]-delta0[:,1]*delta1[:,0]
        inverted+=int((area2<0).sum());zero+=int((area2==0).sum())
        # Non-overlapping encoded triangles have sum area == tile union area.
        geom=sh.polygons(tri[:,:,:2]/128.)
        tile_union=sh.union_all(geom)  # audit exact decoded coords: no second snap round
        overlap+=float(np.abs(area2).sum()/32768.-tile_union.area)
        domains.append(tile_union);triangles+=len(tri);selected+=1
        # count XY-directed edges independently of the Z discontinuity
        for t in tri.tolist():
            for p,q in zip(t,t[1:]+t[:1]):
                u,v=tuple(p),tuple(q)
                if u[:2]>v[:2]:u,v=v,u
                edges[(u[:2],v[:2])][(u[2],v[2])]+=1
    for (u,v),planes in edges.items():
        n=sum(planes.values())
        if n==1:isolated.append((u,v))
        elif n==2 and len(planes)>1:
            step_edges.append((u,v,sorted(planes)))
        elif n!=2:
            nonmanifold+=1
            if len(nonmanifold_examples)<8:nonmanifold_examples.append((u,v,planes.most_common(6)))
    singles=np.array(isolated,dtype=float).reshape(-1,2,2)/128.
    pts=np.unique(singles.reshape(-1,2),axis=0)
    tree=sh.STRtree(sh.points(pts));tp=[]
    for segment in singles:
        s=LineString(segment)
        for j in tree.query(s,predicate='intersects'):
            p=pts[j]
            if not np.any(np.all(p==segment,axis=1)):
                tp.append([segment.tolist(),p.tolist()])
    footprint=sh.union_all(domains)
    result=dict(pack_sha256=hashlib.sha256(b).hexdigest(),physical_sha256=meshdig.hexdigest(),
                eager_bytes=m['eager']['length'],eager_raw=m['eager']['raw_length'],
                pack_bytes=len(b),physical_meshes=selected,indexed_vertices=input_vertices,
                triangles=triangles,area_m2=footprint.area,inverted=inverted,zero=zero,
                overlapping_plan_area_m2=overlap,edge_count=len(edges),boundary_edges=len(isolated),
                t_junctions=len(tp),first_t_junctions=tp[:8],
                manifold_violations=nonmanifold,first_manifold_violations=nonmanifold_examples,
                matched_xy_edges_with_distinct_heights=len(step_edges),
                first_distinct_height_edges=step_edges[:8])
    if expected is not None:
        tol=math.sqrt(2)*.5/128 + 1e-6
        # Footprint metric is distinct from welded triangles: a whole ring
        # removed from the wrong source could be manifold yet be missing.
        eroded=expected.buffer(-tol)
        missing=eroded.difference(footprint)
        outside=footprint.difference(expected.buffer(tol))
        result.update(source_area_m2=expected.area,source_record_sha256=hashlib.sha256(source_file.read_bytes()).hexdigest(),
                     xy_rounding_m=tol,unexplained_missing_area_m2=missing.area,
                     unexplained_extra_area_m2=outside.area,
                     source_boundary_hausdorff_m=float(expected.boundary.hausdorff_distance(footprint.boundary)))
    return result

if __name__=='__main__':
    ap=argparse.ArgumentParser(description=__doc__);ap.add_argument('pack',type=Path)
    ap.add_argument('--domain-wkb',type=Path);ap.add_argument('--out',type=Path)
    args=ap.parse_args();v=audit(args.pack,args.domain_wkb);s=json.dumps(v,indent=2)
    if args.out:args.out.write_text(s+'\n')
    print(s)
    if any(v[k] for k in ('inverted','zero','manifold_violations','t_junctions')) or v['overlapping_plan_area_m2']>1.e-6:
        sys.exit(1)
