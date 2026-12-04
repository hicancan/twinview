"""Preserve one physical position across independently drawn ground materials."""
from __future__ import annotations

from math import ceil, log2
import numpy as np

from .pack import mesh_from


def ground_meshes(soup, tile_m, material_ids, *, fabric=None, independent_materials=()):
    """Encode one exact, power-of-two XYZ lattice over all ground tiles.

    Per-material bounds otherwise produce different decoded metres for the
    *same* authored position. Tile centres and lattice steps are binary-exact.
    Only the existing mesh scale/instance origin are used; no format change.
    """
    out,independent = [],[]
    extent = 0.
    by_tile={}
    for i,j in sorted(set(soup) | (set(fabric[0]) if fabric else set())):
        materials=soup.get((i,j),{})
        xy = (tile_m*(i+.5),tile_m*(j+.5))
        meshes=[]
        for name,part in sorted(materials.items()):
            if name in independent_materials:
                # A horizontal water mesh and its independent retaining wall
                # do not support a walking body. Preserve their original tile
                # origin AND their own (per-mesh) scale, even at a dry shore.
                corner=(i*tile_m,j*tile_m,0.)
                independent.append((corner,mesh_from(part,material_ids[name],corner)))
            elif len(part):
                meshes.append(mesh_from(part,material_ids[name],(*xy,0.)))
        ordinary = [mesh_from(part,material_ids[name],(*xy,0.)) for name,part in
                    sorted((fabric[0].get((i,j),{}) if fabric else {}).items()) if len(part)]
        if not ordinary and not meshes:continue
        z_min = min(m.positions[:,2].min() for m in [*meshes,*ordinary])
        z_max = max(m.positions[:,2].max() for m in [*meshes,*ordinary])
        base = round((z_min+z_max)*.5)
        for m in [*meshes,*ordinary]:
            m.positions[:,2] -= base
            extent = max(extent,float(np.abs(m.positions).max()))
        center=(*xy,float(base))
        out.extend((center,m) for m in meshes)
        if ordinary:by_tile[(i,j)]=[(center,m) for m in ordinary]
    yield from independent
    if not out and not by_tile:
        return
    if out:node_edges(out)
    scale = 2.**ceil(log2(max(extent / 32767.,2.**-16)))
    from .ground_lattice import orient_lattice
    if out:orient_lattice(out,scale)
    if fabric:
        from .ground_fabric import fabric_meshes
        out.extend(fabric_meshes(by_tile,tile_m,*fabric[1:],scale))
    # The one-sheet assembly does not add a second draw to a material
    # already present in the ordinary cells of this eager tile.
    from collections import defaultdict
    groups=defaultdict(list)
    for center,m in out:groups[center,m.material].append(m)
    for (center,mat),parts in sorted(groups.items()):
        mesh=parts[0]
        if len(parts)>1:
            for attr in ('positions','normals','uvs','ao'):
                setattr(mesh,attr,np.concatenate([getattr(q,attr) for q in parts]))
        mesh.position_step_m = scale
        yield center,mesh


def node_edges(meshes):
    """Insert an existing coincident boundary vertex into the opposite facet.

    Assembling two equal grade surfaces does not imply equal triangulation:
    e.g. a road crown can put a station along a much longer plaza edge. After
    int16 rounding an unsplit edge and its two neighbours are no longer the
    same line, opening a physical void. Only points already on the same 3-D
    *segment* participate. A gap, raised kerb, separate tread, wall, water or
    cantilever must not acquire an invented connecting face.
    """
    from shapely import STRtree, linestrings, points
    rows, endpoints, vertices = [], [], []
    for mi,(center,mesh) in enumerate(meshes):
        xyz = mesh.positions + center
        # Index by physical position, not normals/UV seams. 1 micrometre is
        # solely a key for the same author coordinate after polygon clipping.
        _,first,idx = np.unique(np.rint(xyz*1e6).astype(np.int64),axis=0,
                                return_index=True,return_inverse=True)
        f = idx.reshape(-1,3)
        es = np.stack((f,np.roll(f,-1,axis=1)),axis=-1).reshape(-1,2)
        _,indices,counts = np.unique(np.sort(es,axis=1),axis=0,return_index=True,return_counts=True)
        bd = indices[counts == 1]
        if len(bd):
            endpoints.append(xyz[first[es[bd]]])
            vertices.append(xyz[first[np.unique(es[bd])]])
            rows.append(np.stack((np.full(len(bd),mi),bd//3,bd%3),axis=-1))
    if not endpoints:
        return
    segs = np.concatenate(endpoints); faceids = np.concatenate(rows)
    verts = np.concatenate(vertices)
    _, ix = np.unique(np.rint(verts*1e6).astype(np.int64),axis=0,return_index=True)
    verts = verts[ix]
    # A single bulk query; the precise 3-D test below excludes points at the
    # same XY but on another elevation, including non-walkable dry edges.
    ei,vi = STRtree(points(verts[:,:2])).query(linestrings(segs[:,:,:2]),predicate='dwithin',distance=2e-6)
    a,b=segs[ei,0],segs[ei,1]; delta=b-a; candidate=verts[vi]
    d2=np.einsum('ij,ij->i',delta,delta)
    t=np.einsum('ij,ij->i',candidate-a,delta)/np.maximum(d2,1e-18)
    keep = (t > 1e-8) & (t < 1-1e-8) & (d2 > 1e-10)
    keep &= (t*t*d2>1e-12) & ((1-t)*(1-t)*d2>1e-12)
    keep &= np.max(np.abs(candidate-(a+t[:,None]*delta)),axis=1) < 2.e-6
    splits={}
    for e,v,k in zip(ei[keep],vi[keep],t[keep],strict=True):
        mi,fi,side = faceids[e]
        splits.setdefault(mi,{}).setdefault(fi,{}).setdefault(side,[]).append((k,verts[v]))
    for mi,faces in splits.items():
        center,mesh=meshes[mi]
        src=np.column_stack((mesh.positions,mesh.normals,mesh.uvs,mesh.ao)).reshape(-1,3,9)
        keep=np.ones(len(src),dtype=bool)
        others=[]
        for face,sides in sorted(faces.items()):
            keep[face]=False
            tri=src[face]
            boundary=[]
            # If just one edge splits, fan from its opposite corner; otherwise
            # use an interior point so a fan cannot drop a collinear station.
            start=(next(iter(sides))+2)%3 if len(sides)==1 else 0
            for n in range(3):
                e=(start+n)%3; a,b=tri[e],tri[(e+1)%3]
                boundary.append(a)
                for k,pos in sorted(sides.get(e,()),key=lambda v:v[0]):
                    r=a+(b-a)*k; r[:3]=pos-center; boundary.append(r)
            if len(sides)==1:
                others.extend([boundary[0],boundary[i],boundary[i+1]] for i in range(1,len(boundary)-1))
            else:
                middle=tri.mean(axis=0)
                others.extend([middle,v,boundary[(i+1)%len(boundary)]] for i,v in enumerate(boundary))
        extra=np.asarray(others)
        normals=extra[:,:,3:6]
        normals /= np.maximum(np.linalg.norm(normals,axis=2,keepdims=True),1e-12)
        q=np.concatenate((src[keep],extra)).reshape(-1,9)
        mesh.positions,mesh.normals,mesh.uvs,mesh.ao=q[:,:3],q[:,3:6],q[:,6:8],q[:,8]
