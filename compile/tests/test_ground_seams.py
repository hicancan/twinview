import numpy as np
import pytest
from twinview_compile.mesh import Part
from twinview_compile.ground_seams import ground_meshes
from twinview_compile.pack import encode,read_section,Section,Instance


def tripart(name,triangles):
    p=Part(name)
    for a,b,c in triangles:
        p.tri(a,b,c,a[:2],b[:2],c[:2])
    return p


def physical(groups):
    sec=Section()
    for center,mesh in ground_meshes(groups,256.,{'road':0,'paving':1}):
        sec.instances.append(Instance(len(sec.meshes),*center))
        sec.meshes.append(mesh)
    meshes,verts,idx,inst=read_section(encode(sec))
    out={}
    for x,y,z,_,_,_,_,mi,*_ in inst:
        o,n,start,count,sc,mat,_=meshes[mi]
        raw=verts['p'][o:o+n].astype(float)*sc+[x,y,z]
        out[mat]=(sc,raw[idx[start:start+count].reshape(-1,3)])
    return out


@pytest.mark.parametrize('tile_edge',[True,False])
def test_t_joint_welds_the_transmitted_xyz_not_just_the_author_line(tile_edge):
    a=np.array((256. if tile_edge else 80.074,12.141,16.123))
    b=np.array((256. if tile_edge else 123.192,147.776,21.454))
    m=a+.317*(b-a)
    l=m+[-10.,1.,.5]; r=m+[5.,0.,.8]
    p0=tripart('road',[(a,b,l)]); p1=tripart('paving',[(b,m,r),(m,a,r)])
    cells={(0,0):{'road':p0},(1,0):{'paving':p1}} if tile_edge else {(0,0):{'road':p0,'paving':p1}}
    rows=physical(cells); (s,road),(q,paving)=rows[0],rows[1]
    assert s==q
    edges=lambda polys:{tuple(sorted((tuple(v),tuple(np.roll(t,-1,axis=0)[i])))) for t in polys for i,v in enumerate(t)}
    p=lambda xy:tuple(np.rint(xy/s)*s)
    assert set(map(tuple,road.reshape(-1,3))).issuperset((p(a),p(b),p(m)))
    for c,d in ((a,m),(m,b)):
        link=tuple(sorted((p(c),p(d))))
        assert link in edges(road) & edges(paving)
    assert len(road)==2 and len(paving)==2


@pytest.mark.parametrize(('gap','rise'),[(.055,0.),(0.,.17),(0.,.31)])
def test_neither_a_real_horizontal_gap_nor_a_step_becomes_a_new_connection(gap,rise):
    a=np.array((255.8,10.,3.)); b=np.array((255.8,80.,5.))
    m=a+.317*(b-a); off=np.array([gap,0.,rise])
    l=m+[-10.,0.,.5]; r=m+[5.,0.,.8]
    soup={(0,0):{'road':tripart('road',[(a,b,l)]),
                 'paving':tripart('paving',[(b+off,m+off,r+off),(m+off,a+off,r+off)])}}
    rows=physical(soup); (sc,road),(_,paving)=rows[0],rows[1]
    assert len(road)==1 and len(paving)==2
    assert not (set(map(tuple,road.reshape(-1,3))) & set(map(tuple,paving.reshape(-1,3))))
