"""Retriangulate locally where independent rounding would reverse a dry facet."""
from __future__ import annotations

from collections import defaultdict
import numpy as np
from shapely import prepare, STRtree, constrained_delaunay_triangles, get_parts, linestrings, polygons, union_all
from shapely.geometry import Point
from shapely.ops import polygonize


def _area2(t):
    u,v=t[...,1,:2]-t[...,0,:2],t[...,2,:2]-t[...,0,:2]
    return u[...,0]*v[...,1]-u[...,1]*v[...,0]


def orient_lattice(meshes,step):
    """Repartition the affected, connected sheet, never bridge disconnected sheets.

    An upward, sub-grid-width triangle may fold across its neighbour when the
    XYZ lattice is applied. Deleting that triangle is not a remedy: two faces
    or a hole may remain. Patch geometry is overlaid on the *final* XY lattice
    and triangulated there, carrying one sampled physical Z per shared point.
    Overlays, true separate steps and holes retain their own topology.
    """
    faces=[]; refs=[]; world=[]
    for mi,(center,mesh) in enumerate(meshes):
        rows=np.column_stack((mesh.positions,mesh.normals,mesh.uvs,mesh.ao)).reshape(-1,3,9)
        faces.append(rows)
        world.append(rows[:,:,:3]+center)
        refs.extend((mi,i) for i in range(len(rows)))
    pts=np.concatenate(world)
    raw=np.concatenate(faces)
    snap=np.rint(pts/step)
    srca=_area2(pts); snapa=_area2(snap)
    bad=np.nonzero((srca>1.e-9)&(snapa<=0.))[0]
    if not len(bad):
        return
    # 3-D endpoints decide adjacency. Equal XY on another landing is not an
    # edge of this surface; a measured horizontal gap isn't one either.
    _,keys=np.unique(np.rint(pts.reshape(-1,3)*1e6).astype(np.int64),axis=0,return_inverse=True)
    ids=keys.reshape(-1,3)
    owners=defaultdict(list); by_face={}
    for ix in np.nonzero(srca>1.e-9)[0]:
        row=ids[ix]
        es=[(min(a,b),max(a,b)) for a,b in zip(row,np.roll(row,-1))]
        by_face[ix]=es
        for e in es:owners[e].append(ix)
    neighbour=lambda ix:(j for e in by_face[ix] for j in owners[e] if j!=ix)
    affected=set(bad)
    fringe = affected.copy()
    while fringe:
        new = {v for i in fringe for v in neighbour(i) if v not in affected}
        affected.update(new); fringe = new
    unseen=set(affected)
    removed=defaultdict(list); emit=defaultdict(list)
    while unseen:
        seed=min(unseen); unseen.remove(seed); todo=[seed]; patch=[]
        while todo:
            i=todo.pop();patch.append(i)
            for n in neighbour(i):
                if n in unseen:
                    unseen.remove(n);todo.append(n)
        patch.sort(); lookup=set(patch)
        outlines=[]; edges=[]
        for i in patch:
            for k,e in enumerate(by_face[i]):
                js=owners[e]; seg=snap[i,[k,(k+1)%3],:2]
                if len(js)==1 or not all(j in lookup for j in js):
                    outlines.append(seg)
                # Retain all triangle edges: graph snap rounding and face
                # polygonization rescinds folds without smoothing real grades.
                edges.append(seg)
        if not outlines:continue
        lines=np.asarray(edges)
        lines=lines[(lines[:,0]!=lines[:,1]).any(axis=1)]
        if not len(lines):continue
        # Snap-round the *source* coverage before atomizing it. Checking
        # winding against independently rounded, unsplit outline segments
        # can drop a valid cell near a hot pixel on a long oblique boundary.
        domain=union_all(polygons(pts[patch,:,:2]/step),grid_size=1.)
        prepare(domain)
        lines_out=union_all([domain.boundary,union_all(linestrings(lines),grid_size=1.)],grid_size=1.)
        cells=polygonize(lines_out)
        polys=polygons(pts[patch,:,:2])
        tree=STRtree(polys)
        def source(x,y):
            q=Point(x,y)
            hits=tree.query(q,predicate='intersects')
            return patch[min(hits)] if len(hits) else patch[tree.nearest(q)]
        # Shared physical height even when snap rounding adds a crossing.
        zn={}
        def sample(src,x,y):
            p=pts[src]; a,b=p[1,:2]-p[0,:2],p[2,:2]-p[0,:2]
            d=np.array((x,y))-p[0,:2];det=a[0]*b[1]-a[1]*b[0]
            u=(d[0]*b[1]-d[1]*b[0])/det;v=(a[0]*d[1]-a[1]*d[0])/det
            return np.array([1.-u-v,u,v])
        # The untouched collar owns its encoded boundary heights.
        border_z=defaultdict(list); inner_z=defaultdict(list)
        for i in patch:
            for k in range(3):
                p=snap[i,k]; key=tuple(p[:2])
                dist=np.linalg.norm(pts[i,k,:2]-p[:2]*step)
                inner_z[key].append((dist,p[2]))
                for s in (k,(k+2)%3):
                    es=owners[by_face[i][s]]
                    if len(es)==1 or any(j not in lookup for j in es):
                        border_z[key].append((dist,p[2]));break
        for k,vals in inner_z.items():
            zn[k]=min(border_z.get(k,vals))[1]*step
        for ix in patch:
            mi,fi=refs[ix];removed[mi].append(fi)
        for cell in cells:
            cx,cy=cell.representative_point().coords[0]
            if not domain.covers(Point(cx,cy)):continue
            owner=source(cx*step,cy*step); mi,_=refs[owner]
            center,mesh=meshes[mi]
            for sub in get_parts(constrained_delaunay_triangles(cell)):
                xy=np.array(sub.exterior.coords[:3],dtype=float)
                if _area2(xy)<0:xy=xy[[0,2,1]]
                tri=[]
                for k in xy:
                    x,y=k*step;key=tuple(k)
                    if key not in zn:
                        src=source(x,y);w=sample(src,x,y)
                        zn[key]=float(np.rint(w@pts[src,:,2]/step)*step)
                    attr=sample(owner,x,y)@raw[owner]; attr[:3]=np.array([x,y,zn[key]])-center
                    attr[3:6]/=max(np.linalg.norm(attr[3:6]),1e-12)
                    tri.append(attr)
                emit[mi].append(tri)
    for mi,inds in removed.items():
        keep=np.ones(len(faces[mi]),dtype=bool);keep[inds]=False
        out=np.concatenate((faces[mi][keep],np.array(emit[mi]).reshape(-1,3,9))).reshape(-1,9)
        m=meshes[mi][1];m.positions,m.normals,m.uvs,m.ao=out[:,:3],out[:,3:6],out[:,6:8],out[:,8]
