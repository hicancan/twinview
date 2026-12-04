import pytest
from shapely import union_all
from shapely.geometry import Point, box, mapping
from twinview_compile.regional_water import Body, from_layers, partition


def test_level_disagreement_never_becomes_dry_or_two_planes():
    a = Body("a", box(0, 0, 3, 3), 7)
    b = Body("b", box(2, 1, 5, 3), 9.5)
    c = Body("c", box(2, 2, 4, 4), 7)
    p = partition([a, b, c])
    conflict = b.polygon.intersection(a.polygon.union(c.polygon))
    assert p.uncertain.equals(conflict)
    assert p.wet.equals(a.polygon.union(b.polygon).union(c.polygon))
    assert p.by_level[7].equals(a.polygon.union(c.polygon).difference(conflict))
    assert p.by_level[9.5].equals(b.polygon.difference(conflict))
    assert p.by_level[7].intersection(p.by_level[9.5]).area == 0
    assert p.wet.equals(union_all([p.uncertain, *p.by_level.values()]))
    assert [x.keys for x in p.overlaps] == [("a","b"),("a","c"),("b","c")]
    assert partition([c,b,a]).uncertain.equals(p.uncertain)


def test_islands_shared_edges_and_clipping_remain_physical():
    b = Body("island", box(0,0,10,10).difference(box(4,4,6,6)), 2)
    c = Body("touch", box(10,0,12,10), 3)
    d = partition([b,c], clip=box(1,0,11,10))
    assert not d.wet.covers(box(4.5,4.5,5.5,5.5))
    assert d.uncertain.is_empty and not d.overlaps and d.wet.area == 96
    assert len(d.by_level) == 2


def test_ambiguous_inputs_reject_instead_of_taking_last_id():
    b = Body("a", box(0,0,1,1), 1)
    with pytest.raises(ValueError, match="unique"):
        partition([b,b])
    with pytest.raises(ValueError, match="finite"):
        partition([Body("x", b.polygon, float("nan"))])


def test_one_author_control_with_shared_near_contour_and_unknown_query():
    fs = [{"properties": {"id": key}, "geometry": mapping(g)} for key, g in
          (("a", box(0,0,3,3)), ("b", box(2,1,5,3)))]
    levels = {"a": (Point(1,1), -7.), "b": (Point(4,2), -9.)}
    mask = from_layers(fs, lambda g:g, levels, retaining_keys=["a"], clip=box(0,0,5,4))
    assert mask.at(1,1) == ("wet", -7.) and mask.at(4,2) == ("wet", -9.)
    assert mask.at(2.5,2) == ("uncertain", None) and mask.at(4,4) == ("dry", None)
    with pytest.raises(ValueError, match="without a mapped"):
        from_layers(fs, lambda g:g, {**levels, "unmapped": (Point(0,0),0)})
    with pytest.raises(ValueError, match="missing"):
        from_layers(fs, lambda g:g, {})
