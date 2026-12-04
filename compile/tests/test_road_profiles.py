import pytest
from shapely.geometry import box, LineString, mapping
from shapely import union_all
from twinview_compile.road_profiles import plan_roads
from twinview_compile.terrain import Terrain

SRC = {
    'ways': {
        'road': {'width_m': 10.,'crossfall': .02,'material': 'road','family':'carriageway','priority':20},
        'footway': {'width_m': 2.,'crossfall': .015,'material': 'walk','family':'walkway','priority':10},
        'virtual': None,
    }
}
def way(coords,kind='road',id='one',**p):
    return dict(type='Feature',geometry=mapping(LineString(coords)),properties={'kind':kind,'id':id,**p})
def feat(poly,id,**p):
    return dict(type='Feature',geometry=mapping(poly),properties={'id':id,**p})
def plan(rows, **layers):
    return plan_roads({'ways':rows,**layers},lambda g:g,SRC,box(-100,-100,100,100))
def test_curve_width_and_draped_crown_use_the_same_surface_on_both_tiles():
    model = Terrain({(-120.,-120.):-3.6,(-120.,120.):1.2,(120.,-120.):-1.2,(120.,120.):3.6},0.)
    layout = plan([way([(-20,0),(20,0)])])
    assert layout.footprint.area == pytest.approx(400.)
    assert layout.surface_offset(0,0) == pytest.approx(.1)
    assert layout.surface_offset(0,2.5) == pytest.approx(.05)
    assert layout.surface_offset(0,5) == 0
    assert layout.surface_offset(-20,0) == 0
    t = layout.tiled(model, 16)
    zset = []
    for cell, materials in t.items():
        v = materials['road'].positions
        for x,y,z in v:
            assert z == pytest.approx(model.ground(x,y)+layout.surface_offset(x,y),abs=1e-8)
            if abs(x)+abs(y)<1e-8:
                zset.append(z)
    assert len(zset)>=4 and set(round(v,8) for v in zset)=={.1}

def test_midline_has_a_crown_even_without_tin_or_tile_cut():
    roads = plan([way([(25,50),(65,50)])])
    mesh = roads.tiled(None,128)[0,0]['road']
    assert max(v[2] for v in mesh.positions) == pytest.approx(.1)
    assert all(z == 0 for x,y,z in mesh.positions if y in (45.,55.))

def test_ownership_and_paved_paths_are_not_duplicate_route_surfaces():
    raw = [way([(-30,0),(30,0)]),way([(0,-25),(0,25)], 'footway', 'walk'),
           way([(-30,0),(30,0)],'road','duplicate'),way([(5,5),(25,25)],'virtual','cross'),
           way([(5,5),(25,25)],'footway', 'hidden',render=False)]
    water, building, sidewalk, track = box(-26,-3,-21,3),box(9,-3,11,3),box(-5,5,5,12),box(15,-3,17,3)
    roads = plan(raw, waters=[feat(water,'water')], buildings=[feat(building,'building'),
                 feat(box(-15,-4,-10,4),'portal',min_height_m=4)], sports=[feat(track,'track')])
    assert roads.carriageway.intersection(roads.walkway).area == 0.
    before = roads.carriageway
    roads.exclude_walk(sidewalk)
    assert before.equals(roads.carriageway)
    assert roads.footprint.intersection(union_all([water,building,sidewalk,track])).area == 0.
    assert roads.carriageway.covers(box(-15,-4,-10,4))
    assert roads.footprint.symmetric_difference(roads.carriageway.union(roads.walkway)).area == 0.
    assert roads.footprint.area == pytest.approx(sum(p.area for _,p in roads._pieces()),abs=1e-7)
    # Longer data set / different feature order / reversed centreline cannot
    # change the filled road domain or introduce an extra raised junction.
    other = plan(raw[::-1],waters=[feat(water,'water')],buildings=[feat(building,'building')],
                 sports=[feat(track,'track')]).exclude_walk(sidewalk)
    assert other.footprint.equals(roads.footprint)
    assert other.surface_offset(0,0)==roads.surface_offset(0,0)==pytest.approx(.10)

def test_construction_overrides_are_explicit_and_no_untagged_extra_sidewalk():
    model=plan([way([(-25,0),(25,0)],width_m=6,crossfall=.01)])
    assert model.walkway.is_empty
    assert model.footprint.area==pytest.approx(300)
    assert model.surface_offset(0,0)==pytest.approx(.03)
    with pytest.raises(ValueError,match="invalid road"): plan([way([(0,0),(5,0)],width_m=float('nan'))])


def test_compiler_emits_single_realized_road_instead_of_a_parallel_coat(tmp_path):
    """Only one *visible* material owner; walking separately uses the source grade."""
    import json
    import numpy as np
    from shapely.geometry import Point, Polygon
    from twinview_compile.compiler import compile_scene
    from twinview_compile.pack import PHYSICAL_SUPPORT_ONLY, load_pack, read_packed_section
    root=tmp_path/'source'
    (root/'landscape').mkdir(parents=True)
    (root/'vocabulary').mkdir()
    (root/'vocabulary'/'components.json').write_text('{}')
    (root/'vocabulary'/'materials.json').write_text(json.dumps({
        mat:{'base_color':'#556655','metallic':0,'roughness':.8,'pattern':{'kind':'flat'}}
        for mat in ('grass','road','walk')}))
    (root/'landscape'/'trees.geojson').write_text('{"type":"FeatureCollection","features":[]}')
    (root/'landscape'/'ground.json').write_text(json.dumps({
        **SRC,'order':['campuses','ways'],'layers':{'campuses':'grass'}}))
    area=box(-20,-10,20,10)
    layers={k:[] for k in ('greens','buildings','entrances','rooms','floor_plates','cores',
                             'waters','sports','surfaces','context_buildings','landscape_exclusions')}
    layers.update(campuses=[feat(area,'campus')], ways=[way([(-16,0),(16,0)])])
    out=tmp_path/'pack'
    compile_scene(source=root,out=out,layers=layers,forms=[],origin=[0,0],crs='EPSG:32650',
                  local=lambda x:x,to_wgs=lambda x,y:(x,y),site_margin_m=0,labels=False)
    m,blob=load_pack(out)
    meshes,vs,ix,instances=read_packed_section(blob,m['eager'])
    mat_names=[x['id'] for x in m['materials']]
    pts=[(-2.2,1.3),(-2.3,7.2),(9.1,-2.2)]
    supports={True:{key:[] for key in pts},False:{key:[] for key in pts}}
    for tx,ty,tz,_,_,_,_,mesh,_,_,flags,_ in instances:
        support=supports[bool(flags & PHYSICAL_SUPPORT_ONLY)]
        off,nv,start,ni,scale,mat,_=meshes[mesh]
        verts=vs['p'][off:off+nv]*scale+[tx,ty,tz]
        for tri in ix[start:start+ni].reshape(-1,3):
            xyz=verts[tri]
            poly=Polygon(xyz[:,:2])
            for xy in pts:
                if not poly.contains(Point(*xy)):
                    continue
                z=np.dot(np.linalg.solve(np.column_stack((xyz[:,:2],np.ones(3))),xyz[:,2]),[*xy,1.])
                support[xy].append((mat_names[mat],z))
    roads=plan(layers['ways'])
    for xy,rows in supports[True].items():
        assert len(rows)==1 and rows[0][1]==0, (xy,rows)  # explicitly authored flat grade
    for xy,rows in supports[False].items():
        assert len(rows)==1, rows
        mat,z=rows[0]
        assert mat==('road' if abs(xy[1])<5 else 'grass')
        # Pack quantizes positions in metres at tile-scale; 6 mm is finer
        # than a curb and includes independent polygon/vertex rounding.
        assert z==pytest.approx(roads.surface_offset(*xy),abs=.006)
