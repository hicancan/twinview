from types import SimpleNamespace
from shapely import union_all
from shapely.geometry import box, Point, Polygon
import pytest

from twinview_compile.terrain import Terrain,Water
from twinview_compile.terrain_physics import terrain_support

def plane():
    points=[(0.,0.),(0.,10.),(10.,10.),(10.,0.),(3.,2.),(7.,6.)]
    return Terrain({(x,y):10.+.13*x-.09*y for x,y in points},0.)

def check(fs,expected):
    out=list(fs)
    assert union_all([p for p,_ in out]).symmetric_difference(expected).area < 1.e-9
    for p,(x,y,z,dx,dy) in out:
        q=p.representative_point()
        assert z+(q.x-x)*dx+(q.y-y)*dy==pytest.approx(10+.13*q.x-.09*q.y)
    return out

def test_no_region_no_extrapolation_no_area_inferred_from_display():
    t=plane();a=box(-9,1,4,19)
    d,fs,w=terrain_support(t,a,[])
    assert d.equals(box(0,1,4,10)) and w.is_empty
    check(fs,d)
    for unknown in (None,Terrain()):
        d,fs,w=terrain_support(unknown,a,[])
        assert d.is_empty and not list(fs) and w.is_empty
    public=box(-2,4,6,12)
    d,fs,w=terrain_support(Terrain(),a,[],authored_flat=public)
    assert d.equals(a.intersection(public)) and len(list(fs))==1

def test_region_uses_post_grade_facets_not_visual_lod_and_preserves_wet_holes():
    t=plane();d0=box(0,0,10,10).difference(box(3,6,8,8))
    t.domain=d0
    island=box(2,2,3,3);lake=box(1,1,4,4).difference(island)
    n=Water(box(6,2,7,4),-3.)
    t.set_water([n])
    uncertain=box(8,8,9,9)
    t.region=SimpleNamespace(faces=[object()],water=SimpleNamespace(wet=lake.union(uncertain),uncertain=uncertain))
    area=box(0,0,1,1)
    d,fs,w=terrain_support(t,area,[(n,None)])
    assert d.equals(d0) and not d.contains(Point(5,7))
    evidence=check(fs,d)
    assert w.covers(uncertain) and w.covers(n.polygon) and not w.covers(island.representative_point())
    # Changing all visible reconstruction output cannot change this source.
    t.region.faces=[('display_ONLY',8888.)];t.region.lod=[512,4096]
    _,after,w2=terrain_support(t,area,[])
    assert [(p.wkb,z) for p,z in evidence]==[(p.wkb,z) for p,z in after]
    assert w.equals(w2)

def test_raw_wet_envelope_preserves_inlets_islands_and_unrelated_sources():
    t=plane(); near=box(0,0,10,10)
    island=box(3.5,3.5,4.5,4.5)
    lake=Polygon([(2.,2.),(8.,2.),(8.,8.),(7.,8.),(7.,8.6),
                  (6.,8.6),(6.,8.),(2.,8.)], [island.exterior.coords])
    raw_elsewhere=box(9.5,9.5,12.,12.)
    other_claim=box(.1,.1,.5,.5)
    unknown=box(.6,.6,1.,1.)
    t.region=SimpleNamespace(water=SimpleNamespace(wet=other_claim,uncertain=unknown))
    for tolerance in (.01,.8,2.):
        # The visual/near copy can lose the inlet. Its treatment must not make
        # the 5 cm buffered interior of the source inlet walkable.
        simplified=Polygon(lake.exterior).simplify(tolerance).difference(island)
        _,_,wet=terrain_support(t,near,[(Water(simplified,-3.),None)],
                                authored_water=[lake,raw_elsewhere])
        assert wet.covers(lake.buffer(-.05))
        assert wet.covers(Point(6.5,8.45))
        assert wet.covers(other_claim) and wet.covers(unknown)
        assert not wet.covers(island.representative_point())
        assert not wet.covers(Point(6.5,8.8)) and not wet.covers(Point(10.5,10.5))
        assert wet.covers(Point(9.8,9.8))
    # A flat-but-authored scene must honor the same physical exclusions.
    _,_,wet=terrain_support(None, near, [], authored_flat=near, authored_water=(lake,))
    assert wet.equals(lake)
