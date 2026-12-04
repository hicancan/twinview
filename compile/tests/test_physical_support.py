"""Physics is encoded once from the site, not rediscovered by the renderer."""
from collections import Counter
from dataclasses import replace
import numpy as np
import pytest
from shapely import union_all
from shapely.geometry import LineString, Point, Polygon, box
from twinview_compile.mesh import Part, flat
from twinview_compile.pack import (PHYSICAL_SUPPORT_ONLY, Instance, Section, encode, mesh_from,
                                   read_section, write)
from twinview_compile.physical_support import (_surface, occupied_footprints, plane_triangle,
                                                STEP)
from twinview_compile.world_context import bridge

ZERO=(0.,0.,0.,0.,0.)
def tri_soup(domain, facets, wet=Polygon(), solid=Polygon(), structures=()):
    sec=Section()
    for origin,m in _surface(domain,facets,wet,solid,structures):
        sec.instances.append(Instance(len(sec.meshes),*origin,flags=PHYSICAL_SUPPORT_ONLY))
        sec.meshes.append(m)
    return sec

def unpack(section):
    ms,v,ix,instances=read_section(encode(section));f=[]
    for x,y,z,_,_,_,_,k,_,_,flags,_ in instances:
        if not flags & PHYSICAL_SUPPORT_ONLY:continue
        off,n,i,m,step,*_=ms[k]
        xyz=v['p'][off:off+n]*step+[x,y,z]
        f.extend(xyz[ix[i:i+m].reshape(-1,3)])
    return f

def at(tris,x,y):
    result=set()
    for t in tris:
        p,h=plane_triangle(t)
        if p.covers(Point(x,y)):
            a,b,c,sx,sy=h
            result.add(round(c+(x-a)*sx+(y-b)*sy,7))
    return sorted(result)

def test_ordinary_topology_is_closed_on_final_grid_across_cells_and_terrain_facets():
    # Four tiles with an oblique edge that crosses their common XY boundaries.
    outline=box(252,-4,260,4)
    low=Polygon([(252,-4),(260,-4),(260,2.37),(252,-1.61)])
    high=outline.difference(low); plane=(256.,0.,2.,.125,-.0625)
    sec=tri_soup(outline,[(low,plane),(high,plane)])
    tri=unpack(sec)
    sheet=union_all([Polygon(t[:,:2]) for t in tri])
    assert sheet.equals(outline)
    assert sum(Polygon(t[:,:2]).area for t in tri)==pytest.approx(sheet.area)
    edges=Counter()
    for t in tri:
        for u,v in zip(t,np.roll(t,1,axis=0)):
            edges[tuple(sorted((tuple(u),tuple(v))))]+=1
    for (u,v),n in edges.items():
        mid=Point((u[0]+v[0])/2,(u[1]+v[1])/2)
        assert n==(1 if outline.boundary.covers(mid) else 2), (u,v,n)
        assert abs(u[2]-(2+(u[0]-256)*.125-u[1]*.0625))<=STEP/2
    assert any(p[0]==256 for t in tri for p in t)
    assert len(sec.meshes)==4

def test_dry_holes_structures_and_render_decoration_are_independent():
    dom=box(0,0,16,8)
    lake=box(1,1,4,4).difference(box(2,2,3,3))
    solid=box(11,1,14,3)
    hole=box(6,5,7,7)
    known=dom.difference(hole)
    steps=box(8,0,10,6)
    levels=[(box(8,0,9,6),(0,0,.125,0,0)),(box(9,0,10,6),(0,0,.375,0,0))]
    sec=tri_soup(dom,[(known,ZERO)],lake,solid,[('entry',{'hole':steps,'faces':levels})])
    before=unpack(sec)
    # A raised decorative seam, a tipped false coat on >90% of the actual
    # surface, and visual geometry drawn across a real hole: no change.
    for p,z in [(box(4.13,0,4.29,8),.03),(dom,.51),(hole,1.)]:
        part=Part('test');flat(part,p,z)
        mesh=mesh_from(part,0)
        if p.equals(dom):mesh.positions[:,2]+=mesh.positions[:,0]*.24
        sec.instances.append(Instance(len(sec.meshes),0.,0.,0.));sec.meshes.append(mesh)
    after=unpack(sec)
    assert np.array_equal(before,after)
    for pos, expected in [((4.18,3),[0]),((6.2,6),[]),((1.4,1.5),[]),((2.4,2.5),[0]),
                          ((11.3,1.9),[]),((8.3,2.13),[.125]),((9.4,1.3),[.375])]:
        assert at(after,*pos)==expected
    # The genuine rise is not smoothed even where a painter covered it.
    assert at(after,9,2.17)==[.125,.375]

def test_real_slope_only_and_no_contradictory_ordinary_overlap():
    a=box(0,0,4,4); r=box(1,0,3,4)
    ramp=(1.,0.,0.,.125,0.)
    sec=tri_soup(a,[(a,ZERO)],structures=[('entry',{'hole':r,'faces':[(r,ramp)]})])
    assert at(unpack(sec),2,1.25)==[.125]
    with pytest.raises(ValueError,match='overlapping ordinary'):
        tri_soup(a,[(a,ZERO),(r,(0,0,.25,0,0))])

def test_portal_span_upper_clearance_and_real_hole_remain_free():
    foot=box(0,0,9,5).difference(box(3,2,4,3))
    footprints={'wall':foot,'hall':box(20,0,22,4),'gate':box(30,0,40,3)}
    data={i:{'properties':{'min_height_m':4 if i=='hall' else 0}} for i in footprints}
    masses={'gate':[(box(30,0,31,3),0,9),(box(39,0,40,3),0,9),(footprints['gate'],5,9)]}
    cut={'building':'wall','entrance':'a','level':1,'span':[(1,0),(2,0)],'reveal_m':.4}
    solids=occupied_footprints(data,footprints,masses,[cut],[box(50,0,52,2)])
    for xy in [(1.5,.2),(3.5,2.5),(21,2),(35,1)]:
        assert not solids.covers(Point(xy))
    for xy in [(1.5,.6),(30.5,1),(39.5,1),(51,1)]:
        assert solids.covers(Point(xy))

def test_only_structural_deck_spans_water_and_bank_join_does_not_inherit_paint():
    line=LineString([(0,0),(36,0)]); lake=box(8,-8,28,8)
    spec={'extension_m':4.,'arch_rise_m':.72,'deck_thickness_m':.32,'deck_m':6.4,'carriage_m':4.,
          'rail_h_m':1.1,'post_spacing_m':3.,'pier_fractions':[.33,.67],
          'materials':{'deck':'concrete','road':'asphalt','pier':'stone'}}
    class Field:
        def ground(self,x,y):return .001*x+.015*y
        def height(self,x,y):return -1.
    # Change display elevation only. Neither the registered bridge deck nor
    # the no-support water beside it is derived from the visible strip.
    p=[];q=[]
    for road,profiles in ((.08,p),(.32,q)):
        bridge(line,line,lake,spec,road,lambda *_:None,Field(),support_profiles=profiles)
    assert p==q
    s=unpack(tri_soup(box(0,-10,36,10),[(box(0,-10,36,10),(0,0,0,.001,.015))],
                      lake,structures=[('bridge',p[0])]))
    assert at(s,18,0)[0]==pytest.approx(.72+.018,abs=.01)
    assert at(s,18,3.6)==[] and at(s,18,-3.6)==[]
    for xy in ((4,0),(32,0),(4,1.),(32,-1.)):
        assert at(s,*xy)[0]==pytest.approx(Field().ground(*xy),abs=STEP)
    assert at(s,14,1.8) and at(s,27,-2)

def test_enforce_eager_only_after_quantization_winding_and_no_silent_fallback(tmp_path):
    a=box(0,0,4,4);base=tri_soup(a,[(a,ZERO)])
    manifest={'ground_support':{'format':'heightfield-walk/1'},'materials':[{'pattern':{'kind':'flat'}}]}
    def save(sec,**args):
        return write(tmp_path,dict(manifest),args.get('palette',Section()),sec,args.get('chunks',[]))
    save(base)
    with pytest.raises(ValueError,match='requires eager faces'):save(Section())
    for kw in ({'flags':PHYSICAL_SUPPORT_ONLY|2},{'building':0},{'room':0},{'yaw':.1},{'mesh':99}):
        with pytest.raises(ValueError,match='identity eager-local'):save(Section(base.meshes,[replace(base.instances[0],**kw)]))
    with pytest.raises(ValueError,match='eager only'):
        save(base,chunks=[('one',(0,0,1,1),[],base,['ground'])])
    with pytest.raises(ValueError,match='also be visual'):
        save(Section(base.meshes,[*base.instances,replace(base.instances[0],flags=0)]))
    with pytest.raises(ValueError,match='repeated physical ground support mesh'):
        save(Section(base.meshes,[*base.instances,replace(base.instances[0],x=2.)]))
    for order in ([0,2,1],[0,0,2]):
        bad=replace(base.meshes[0],positions=base.meshes[0].positions[order])
        with pytest.raises(ValueError,match='upward'):save(Section([bad],base.instances))
    with pytest.raises(ValueError,match='identity eager-local'):
        write(tmp_path,{'materials':manifest['materials']},Section(),base,[])

def test_continuous_inclined_face_and_landing_have_one_z_despite_xy_rounding():
    # Upper joint rounds laterally. Sampling the ramp at snapped X but
    # its landing at original X rounds to a *different* 7.8125 mm height.
    # TIN diagonals under the structure must not subdivide it into extra steps.
    lo=.013; joint=1.027; hi=2.047; grade=.5; peak=.1295
    outer=box(-1,-2,3,4)
    l=Polygon([(-1,-2),(3,-2),(3,3),(-1,1)])
    band=[(box(lo,-1,joint,2),(joint,0,peak,grade,0)),
          (box(joint,-1,hi,2),(joint,0,peak,0,0))]
    decl=('entry',{'hole':box(lo,-1,hi,2),'faces':band})
    tri=unpack(tri_soup(outer,[(l,ZERO),(outer.difference(l),ZERO)],structures=[decl]))
    x=round(joint/STEP)*STEP; expected=round(peak/STEP)*STEP
    for y in (-.95,.42,1.64):
        assert at(tri,x,y)==[expected]
    # On the other end the top is *actually* above ground and must not weld.
    x=round(hi/STEP)*STEP
    assert at(tri,x,.42)==[0.,expected]

def test_atrium_uses_only_real_wings_glazed_hall_and_returns_as_solids():
    from types import SimpleNamespace
    from twinview_compile.entry_transitions import Basis
    from twinview_compile.building import occupied_volumes
    from twinview_compile.atrium import occupied_front
    fr=Basis.for_facing('W')
    wall=box(11,-4,20,4)
    index={'solid':[(wall,0,9)],'awning':[(box(0,-3,11,3),0,5)],
           'atrium':[(box(10,-2,12,2),0,7)],'rim':[(box(6,-3,13,3),0,15)]}
    prof={'shells':['solid'],'canopy':'awning','atrium':'atrium','crown':'rim','entry_transition':'stairs'}
    masses=[v for row in index.values() for v in row]
    bodies=[*occupied_volumes({'terraced_atrium':prof},masses,index),
            *occupied_front(prof,index,SimpleNamespace(frame=fr))]
    filled=union_all([poly for poly,low,top in bodies if low==0])
    for real in [(15,0),(11,0),(9,2.5),(9,-2.5)]:assert filled.covers(Point(real))
    for open_under_roof in [(2,0),(6.5,-2.5),(6.5,2.5)]:assert not filled.covers(Point(open_under_roof))
