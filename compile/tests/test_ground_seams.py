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


def test_rounding_that_folds_a_shared_sliver_cannot_make_a_duplicate_surface():
    from shapely.geometry import Polygon,Point
    from shapely import union_all
    # The outer four points set the physical domain; m lies 0.18 mm
    # to the left of a--b. Its independent int16 position lies on the right.
    step=1/128
    a=np.array([2.01234,12.02091]); b=np.array([173.12345,130.02376]); e=b-a
    outward=np.array([-e[1],e[0]])/np.linalg.norm(e)
    def sign(p):
        u=np.rint(b/step)-np.rint(a/step);v=np.rint(p/step)-np.rint(a/step)
        return u[0]*v[1]-u[1]*v[0]
    m=next(v for t in np.linspace(.2,.7,500) if sign(v:=a+t*e+.00018*outward)<0)
    c=(a+b)*.5+outward*38; d=(a+b)*.5-outward*34
    def xyz(p):return (*p,.013*p[0]+.009*p[1])
    abcd=Polygon([a,d,b,c])
    def tr(name,tri):return tripart(name,[[xyz(p) for p in row] for row in tri])
    soup={(0,0):{'road':tr('road',[(a,b,m),(a,m,c),(m,b,c)]),
                 'paving':tr('paving',[(b,a,d)])}}
    # Anchor tile-scale precision with an independent dry bridge landing; the
    # air gap between it and the two joined materials is not part of the patch.
    soup[1,0]={'road':tr('road',[(np.array([256.,64.]),np.array([260.,64.]),np.array([256.,75.]))])}
    from twinview_compile.ground_seams import ground_meshes
    from twinview_compile.pack import Section,Instance,read_section,encode
    sec=Section()
    for center,mesh in ground_meshes(soup,256.,{'road':0,'paving':1}):
        sec.instances.append(Instance(len(sec.meshes),*center));sec.meshes.append(mesh)
    meshes,verts,idx,inst=read_section(encode(sec))
    faces=[]
    for x,y,z,_,_,_,_,ref,*_ in inst:
        o,n,start,count,s,_,_=meshes[ref]
        assert s==step
        ps=verts['p'][o:o+n].astype(float)*s+[x,y,z]
        for t in ps[idx[start:start+count].reshape(-1,3)]:
            poly=Polygon(t[:,:2]); assert poly.exterior.is_ccw and poly.area>0
            if x<256: faces.append(poly)
            # New vertices sample the existing nonzero slope, not a flat fill.
            assert np.max(np.abs(t[:,2]-(.013*t[:,0]+.009*t[:,1])))<s
    cover=union_all(faces)
    assert sum(p.area for p in faces)-cover.area < 1e-8
    assert cover.symmetric_difference(abcd).area < abcd.length*step
    assert cover.covers(Point((a+b)*.5)) and not cover.covers(Point(220,120))


def test_dry_fabric_keeps_real_water_wall_opening_and_raised_landing_separate():
    from shapely import get_parts,union_all
    from shapely.geometry import box,LineString,Polygon,Point
    from twinview_compile.mesh import flat
    pool=box(250.,.5,253.,3.); solid=box(260.,.5,262.,2.8); tread=box(254.,2.,258.,5.)
    area=box(244.,0.,269.,12.)
    dry=area.difference(union_all([pool,solid,tread]))
    road=dry.intersection(LineString([(243.,6.),(269.,7.)]).buffer(2.1))
    plaza=dry.intersection(box(254.,0.,269.,10.)).difference(road)
    lawn=dry.difference(road.union(plaza))
    grades=lambda x,y:.013*x+.021*y
    mats={'grass':0,'road':1,'paving':2,'water':3,'stair':4}
    sources={(0,0):{},(1,0):{}}; other={(0,0):{},(1,0):{}};covers={}
    for tile,group in sources.items():
        i,_=tile; extent=box(256.*i,0.,256.*(i+1),256.)
        for mat,g in [('grass',lawn),('road',road),('paving',plaza),('water',pool),('stair',tread)]:
            p=Part(mat); zz=1.2 if mat=='water' else .17 if mat=='stair' else 0.
            for face in get_parts(g.intersection(extent)):
                if face.geom_type!='Polygon' or face.area<1e-9:continue
                flat(p,face,zz)
                if mat in ('grass','paving'):covers.setdefault(tile,[]).append(face)
            if mat!='water':p.positions=[(x,y,z+grades(x,y)) for x,y,z in p.positions]
            if len(p):(group if mat not in ('water','stair') else other[tile])[mat]=p
    fabric=(sources,road,covers,grades,lambda x,y:(0.,0.,1.))
    sec=Section()
    for center,mesh in ground_meshes(other,256.,mats,fabric=fabric):
        sec.instances.append(Instance(len(sec.meshes),*center));sec.meshes.append(mesh)
    meshes,verts,ix,instances=read_section(encode(sec)); faces={}
    for x,y,z,_,_,_,_,ref,*_ in instances:
        a,n,start,count,s,mat,_=meshes[ref]
        pts=verts['p'][a:a+n].astype(float)*s+[x,y,z]
        faces.setdefault(mat,[]).extend(pts[ix[start:start+count].reshape(-1,3)])
    drypolys=[Polygon(t[:,:2]) for mat in (0,1,2) for t in faces[mat]]; actual=union_all(drypolys)
    # True 3-D boundaries: no topological fill across a wet hole, obstacle
    # void, or raised tread. Let the separate owners represent their own Z.
    for obstacle in (pool,solid,tread):
        assert actual.intersection(obstacle.buffer(-.006)).area==0.
    assert sum(g.area for g in drypolys)-actual.area<1e-8
    assert actual.symmetric_difference(dry).area<dry.length*.008
    for kind,xyzs in faces.items():
        for t in xyzs:
            expected=(np.full(3,1.2) if kind==mats['water'] else
                      grades(t[:,0],t[:,1])+(.17 if kind==mats['stair'] else 0.))
            np.testing.assert_allclose(t[:,2],expected,atol=.004,rtol=0)
    assert min(abs(t[:,0].min()-256.) for t in faces[1])==0.


def test_nonwalkable_water_keeps_its_exact_existing_wire_geometry():
    from twinview_compile.pack import mesh_from
    water=tripart('water',[((358.615,9.871,-13.412),(368.171,11.459,-13.412),(353.54,18.76,-13.412))])
    corner=(256.,0.,0.)
    source=Section([mesh_from(water,0,corner)],[Instance(0,*corner)])
    packed=Section()
    for center,m in ground_meshes({(1,0):{'water':water}},256.,{'water':0},independent_materials={'water'}):
        packed.meshes.append(m);packed.instances.append(Instance(0,*center))
    assert encode(source)==encode(packed)
