"""Real seams, CRS checks and planar coverage; no external map or DEM required."""
import hashlib
import json

import numpy as np
import pytest
from shapely import union_all
from shapely.geometry import box, Point, Polygon

from twinview_compile.ground import tiles
from twinview_compile.regional_terrain import Field, context_meshes, extend
from twinview_compile.terrain import Terrain, Water


def source(tmp_path, **kwargs):
    axis=np.arange(-1024,1025,32)
    x,y=np.meshgrid(axis,axis)
    raw=np.rint(200+80*np.sin(x/251.)+35*np.cos(y/95.)).astype('<i2').tobytes()
    (tmp_path/'sample.bin').write_bytes(raw)
    spec={'format':'regional-heightfield/1','size':[len(axis)]*2,'grid_file':'sample.bin',
          'sha256':hashlib.sha256(raw).hexdigest(),'unit_m':.1,'step_m':32,
          'origin_xy_m':[-1024,-1024],'core_xyxy_m':[-256,-256,256,256],
          'tile_m':256,'mesh_tile_m':512,'collar_m':128,'projected_origin_m':[15,66],
          'horizontal_crs':'test','vertical_crs':'testZ','vertical_origin_m':20.,
          'lod':[{'through_m':256,'step_m':64},{'through_m':512,'step_m':128},
                 {'through_m':None,'step_m':256}], 'source':{'product':'synthetic'}}
    spec.update(kwargs)
    p=tmp_path/'index.json'; p.write_text(json.dumps(spec))
    return p


def field(p):
    return Field.load(p,origin_m=[15,66],vertical_origin_m=20.,horizontal_crs='test')


def fixture():
    return Terrain({(-300.,-300.):3.,(-300.,300.):12.,(300.,-300.):6.,(300.,300.):16.,
                    (-150.,72.):22.,(60.,-110.):-12.,(144.,140.):6.},20.,datum_info={'crs':'testZ'})


@pytest.mark.parametrize('change',[
    {'projected_origin_m':[15,67]}, {'vertical_origin_m':25.}, {'grid_file':'../sample.bin'},
    {'sha256':'0'*64}, {'size':[65,66]}, {'core_xyxy_m':[-260,-256,256,256]},
    {'lod':[{'through_m':None,'step_m':96}]}, {'unit_m':0},
])
def test_bad_or_ambiguous_grid_fails(tmp_path,change):
    with pytest.raises(ValueError):
        field(source(tmp_path,**change))


def test_shared_collar_tin_and_lod_seams(tmp_path):
    t=fixture(); f=field(source(tmp_path))
    before=[(x,y,t.ground(x,y)) for x in np.arange(-256.,256.5,16) for y in np.arange(-256.,256.5,16)]
    water=Water(box(-22,-12,18,15),-.25,visible=box(-22,-12,18,15))
    t.set_water([water])
    reg=extend(t,f)
    assert set(reg.tiles.values())=={64,128,256} and t.height(0.,0.)==water.height_m
    assert max(abs(t.ground(x,y)-z) for x,y,z in before)<1.e-8
    polys=[g.polygon for g in t.facets]
    assert abs(sum(p.area for p in polys)-t.domain.area)<1.e-6
    assert union_all(polys).symmetric_difference(t.domain).area<1.e-6
    # Check every facet at vertices AND edge midpoints against all incident
    # facets, including T-junctions along the cut through the original TIN.
    for face in t.facets:
        for a,b in zip(face.points,face.points[1:]+face.points[:1]):
            x,y=(a[0]+b[0])/2,(a[1]+b[1])/2; pt=Point(x,y)
            hits=t._index.query(pt,predicate='intersects')
            assert all(abs(t.facets[i].height(x,y)-face.height(x,y))<1.e-8 for i in hits)
    assert t.ground(768.,768.) == pytest.approx(f.height(768.,768.),abs=1.e-8)


def test_fill_is_disjoint_and_keeps_painted_base(tmp_path):
    t=fixture()
    f=field(source(tmp_path))
    extend(t,f)
    patch=box(-15,-120,87,256)
    soup=tiles([('grass',patch,0.)],patch.bounds,terrain=t)
    meshes=list(context_meshes(t,soup,'grass'))
    filled=[]
    for _,p in meshes:
        tris=np.asarray(p.positions).reshape(-1,3,3)
        filled.extend(Polygon(v[:,:2]) for v in tris)
    shape=union_all(filled)
    assert shape.intersection(patch).area<1.e-6
    assert shape.union(patch).symmetric_difference(t.domain).area<1.e-6
    assert abs(sum(p.area for p in filled)-shape.area)<1.e-6

def test_fill_accepts_joined_parts_without_overwriting_their_support(tmp_path):
    from twinview_compile.road_profiles import append_road_tiles

    terrain = fixture()
    extend(terrain, field(source(tmp_path)))
    one, two = box(8, 8, 21, 25), box(25, 26, 35, 37)
    soup = tiles([('grass', one, 0.)], one.bounds, terrain=terrain)
    second = tiles([('grass', two, 0.)], two.bounds, terrain=terrain)
    append_road_tiles(soup, second)
    parts = list(context_meshes(terrain, soup, 'grass'))
    filled = union_all([Polygon(tri[:, :2]) for _, part in parts
                        for tri in np.asarray(part.arrays()[0]).reshape(-1, 3, 3)])
    reserved = one.union(two)
    assert filled.intersection(reserved).area < 1.e-6
    assert filled.union(reserved).symmetric_difference(terrain.domain).area < 1.e-6

def test_context_does_not_restore_cut_under_physical_transitions(tmp_path):
    terrain = fixture()
    extend(terrain, field(source(tmp_path)))
    reserved = box(230, -13, 280, 18)  # A physical owner crosses the TIN/DEM seam.
    parts = context_meshes(terrain, {}, 'grass', reserved_surfaces=[reserved])
    filled = union_all([Polygon(tri[:, :2]) for _, part in parts
                        for tri in np.asarray(part.arrays()[0]).reshape(-1, 3, 3)])
    assert filled.intersection(reserved).area < 1.e-6
    assert filled.union(reserved).symmetric_difference(terrain.domain).area < 1.e-6

def test_preserve_positive_footprint_not_the_whole_working_envelope(tmp_path):
    t=fixture(); f=field(source(tmp_path))
    evidence=box(-72,-70,60,95)
    interior=[(x,y,t.ground(x,y)) for x in range(-70,61,6) for y in range(-65,96,9)]
    old_mountain=t.ground(192,128)
    reg=extend(t,f,footprint=evidence)
    assert reg.protected.covers(evidence) and reg.protected.area<reg.core.area/2
    assert max(abs(t.ground(x,y)-base) for x,y,base in interior)<1.e-7
    assert abs(old_mountain-f.height(192,128))>1.
    assert t.ground(192,128)==pytest.approx(f.height(192,128))
    assert abs(sum(f.polygon.area for f in t.facets)-t.domain.area)<1.e-6


def test_sparse_viewshed_domain_not_rectangular_and_includes_working_core(tmp_path):
    runs=[[j,-4,3 if j>=0 else 2] for j in range(-4,4)]
    f=field(source(tmp_path,tile_rows=runs));t=fixture()
    extend(t,f)
    assert not t.domain.covers(Point(950,-900))
    assert t.domain.covers(Point(950,900))
    assert union_all([v.polygon for v in t.facets]).symmetric_difference(t.domain).area < 1.e-6
    with pytest.raises(ValueError,match='working core'):
        field(source(tmp_path,tile_rows=[[3,-4,3]])).tile_layout()
    with pytest.raises(ValueError,match='repeated'):
        field(source(tmp_path,tile_rows=runs+runs[:1])).tile_layout()


def test_wet_unknown_and_reserved_cuts_survive_background_fill(tmp_path):
    from twinview_compile.regional_water import Body, partition
    gp=[box(-138,-108,47,95),box(10,-32,119,150)]
    t=fixture();r=extend(t,field(source(tmp_path)))
    r.water=partition([Body('a',gp[0],2.),Body('b',gp[1],-3.)])
    cuts=[box(-9,-405,9,-200),box(655,121,681,222)]
    parts=list(context_meshes(t,{},'grass',reserved_surfaces=cuts))
    plane=[];dry=[]
    for _,part in parts:
        verts=np.asarray(part.positions).reshape(-1,3,3)
        clips=[Polygon(tri[:,:2]) for tri in verts]
        if part.material=='water':
            assert all(len(set(tri[:,2]))==1 and tri[0,2] in (2.,-3.) for tri in verts)
            plane+=clips
        else:dry+=clips
    assert union_all(dry).intersection(r.water.wet).area<1.e-6
    assert union_all(plane).symmetric_difference(r.water.wet.difference(r.water.uncertain)).area<1.e-6
    assert union_all(dry+plane).intersection(union_all(cuts)).area<1.e-6


def test_both_confirmed_dry_shores_keep_their_own_level(tmp_path):
    from twinview_compile.regional_water import Body, partition
    from twinview_compile.regional_terrain import tie_regional_water
    t=fixture();field_=field(source(tmp_path))
    extend(t,field_,footprint=box(-30,100,40,160))
    # The dry slit is just over twice the width of the 0.65 m shore lip.
    a=box(-60.12,-45.27,-2.7,60.456);b=box(-1.13,-42.37,34.36,55.567)
    wet=partition([Body('outer-a',a,-3.7),Body('outer-b',b,2.6)])
    tie_regional_water(t,wet)
    for y in (-30,0,38):
        assert t.ground(-2.5,y)==pytest.approx(-3.7,abs=1.e-6)
        assert t.ground(-1.33,y)==pytest.approx(2.6,abs=1.e-6)


def test_confirmed_shores_ignore_artificial_zero_area_subtraction_edges(tmp_path):
    from twinview_compile.regional_water import Body, partition
    from twinview_compile.regional_terrain import tie_regional_water
    t=fixture();extend(t,field(source(tmp_path)),footprint=box(-33,122,44,165))
    # Simulate an overlay artifact in the union only: protects actual
    # source polygons, not a sliver produced by self-subtraction.
    from dataclasses import replace
    p=box(-50.5,-65,11,32)
    q=box(62,-58.1,107,26.3)
    wet=partition([Body('p',p,-8.4),Body('q',q,-1.5)])
    wet=replace(wet,wet=wet.wet.union(box(11,-61.,11.0000000003,25.)))
    tie_regional_water(t,wet)
    assert t.ground(11.2,-7)==pytest.approx(-8.4,abs=1.e-7)

def test_context_respects_fabric_output_not_only_preassembly_soup(tmp_path):
    terrain = fixture()
    extend(terrain, field(source(tmp_path)))
    # Output from the road fabric is not present in the separate preassembly soup.
    tri = np.asarray(((8, 8, 0), (21, 8, 0), (8, 25, 0)), dtype=float)
    parts = context_meshes(terrain, {}, 'grass', emitted_ground={(0, 0): [tri]})
    filled = union_all([Polygon(face[:, :2]) for _, part in parts
                        for face in np.asarray(part.arrays()[0]).reshape(-1, 3, 3)])
    reserved = Polygon(tri[:, :2])
    assert filled.intersection(reserved).area < 1.e-6
    assert filled.union(reserved).symmetric_difference(terrain.domain).area < 1.e-6
