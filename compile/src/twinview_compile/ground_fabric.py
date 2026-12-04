"""One physical planar complex for road and paving, on the transmitted grid."""
from collections import defaultdict
import numpy as np
from shapely import STRtree, constrained_delaunay_triangles, get_parts, linestrings, polygons, prepare, set_precision, union_all
from shapely.affinity import scale as rescale
from shapely.geometry import Point, box
from shapely.ops import polygonize

from .ground_lattice import _area2
from .pack import Mesh


def fabric_meshes(cells,tile,footprint,covers,height,normal_at,step):
    """No grade is inferred from independently quantized paint boundaries.

    The mask is the exact author-domain union (minus true holes), not an
    extrapolation from whichever triangle is nearest. Ink and roadway share
    all XY nodes, as well as exactly one physical height at each vertex.
    """
    z_cache={};n_cache={}
    for (i,j), meshes in sorted(cells.items()):
        cell=box(i*tile,j*tile,(i+1)*tile,(j+1)*tile)
        support=union_all([footprint.intersection(cell),*covers.get((i,j),())],grid_size=1e-7)
        domain=set_precision(rescale(support,xfact=1/step,yfact=1/step,origin=(0,0)),1.)
        if domain.is_empty:continue
        prepare(domain)
        center=meshes[0][0]
        ps=[]; ns=[]; mats=[]
        for _,m in meshes:
            pp=m.positions.reshape(-1,3,3)+center
            # True vertical geometry (banks / authentic risers) never enters
            # this explicitly declared common horizontal ownership layer.
            ps.append(pp);ns.append(m.normals.reshape(-1,3,3))
            mats.extend([m.material]*len(pp))
        ps=np.concatenate(ps); ns=np.concatenate(ns)
        tris=polygons(ps[:,:,:2]);tree=STRtree(tris)
        # Retain every plane crease, crown station and original material
        # boundary, but do not make an internal flat diagonal a constraint.
        # Dissolve triangles by original material+plane before snap rounding.
        delta=ps[:,1:]-ps[:,:1];norm=np.cross(delta[:,0],delta[:,1])
        group=defaultdict(list)
        for n,(face,normal,mat) in enumerate(zip(ps,norm,mats,strict=True)):
            if abs(normal[2])<1e-11:continue
            sx,sy=-normal[:2]/normal[2];b=face[0,2]-np.dot([sx,sy],face[0,:2])
            group[(mat,round(sx,9),round(sy,9),round(b,6))].append(n)
        edges=[]
        for indices in group.values():
            area=tris[indices[0]] if len(indices)==1 else union_all(tris[indices])
            if not area.is_empty:
                edges.append(rescale(area.boundary,xfact=1/step,yfact=1/step,origin=(0,0)))
        # Snap-round once for *all* roles. Keep the actual footprint itself
        # separate from internal linework: inlays own colour, never support.
        noded=union_all([domain.boundary,*edges],grid_size=1.)
        drawn=defaultdict(lambda:[[],[],[]])
        for poly in polygonize(noded):
            q=poly.representative_point()
            if not domain.covers(q):continue
            qp=Point(q.x*step,q.y*step)
            hits=tree.query(qp,predicate='intersects')
            idx=min(hits) if len(hits) else tree.nearest(qp)
            pos,nor,uv=drawn[mats[idx]]
            # True normals remain smooth across a road and represent the
            # original terrain rather than a spurious one-cell stair-step.
            for t in get_parts(constrained_delaunay_triangles(poly)):
                xyz=np.array(t.exterior.coords[:3],dtype=float)*step
                if _area2(xyz)<0:xyz=xyz[[0,2,1]]
                for x,y in xyz:
                    key=(x,y)
                    if key not in z_cache:z_cache[key]=float(np.rint(height(x,y)/step)*step)
                    pos.append((x-center[0],y-center[1],z_cache[key]-center[2]))
                    if key not in n_cache:n_cache[key]=normal_at(x,y)
                    nor.append(n_cache[key]);uv.append((x,y))
        for mat,(p,n,u) in sorted(drawn.items()):
            yield center,Mesh(mat,np.array(p),np.array(n),np.array(u),np.ones(len(p)))
