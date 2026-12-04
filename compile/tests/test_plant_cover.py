"""Physical cover is positive evidence for a grove, not a synonym for green."""
from copy import deepcopy

import pytest
from shapely.geometry import LineString, box, mapping
from twinview_compile.planting import plant


def feature(key, geom, **props):
    return {"properties": {"id": key, **props}, "geometry": mapping(geom)}


def fixture():
    types = ["grass", "meadow", "scrub", "woodland", None]
    layers = {k: [] for k in ("buildings", "waters", "sports", "surfaces", "ways", "greens")}
    for i, cover in enumerate(types):
        layers["greens"].append(feature(str(i), box(i*40, 0, i*40+36, 36),
                                        **({"cover": cover} if cover else {})))
    layers["ways"] = [feature("road", LineString([(0, 25), (160, 25)]), kind="street")]
    rules = {"ways": {"street": {"width_m": 3}}}
    spec = {
        "seed": 10, "minimum_spacing_m": 3., "building_clearance_m": 1., "water_clearance_m": .5,
        "way_clearance_m": .25, "roads": {"street": {"species": "camphor", "spacing_m": 8, "offset_m": 3}},
        "greens": {"minimum_area_m2": 10, "cluster_radius_m": 3, "area_per_cluster_m2": 300,
                   "attempts_per_cluster": 20, "species": ["camphor"], "weights": [1], "tree_covers": ["woodland"]},
    }
    return layers, rules, spec


def run(spec, layers, rules):
    return plant(layers, lambda g: g, rules, spec, box(0, 0, 200, 40))


def test_only_observed_woodland_gets_generic_canopy_and_road_rows_do_not_move():
    layers, rules, spec = fixture()
    plants = run(spec, layers, rules)
    unfiltered = deepcopy(spec)
    del unfiltered["greens"]["tree_covers"]
    before = run(unfiltered, layers, rules)
    def rows(plants):
        return [(p.wkt, props) for p, props in plants if props["rule"] == "road"]
    regular = [p for p, props in plants if props["rule"] == "green"]
    assert regular and all(box(120, 0, 156, 36).contains(p) for p in regular)
    assert any(p.x < 100 for p, props in before if props["rule"] == "green")
    assert rows(plants) == rows(before) and len(rows(plants)) > 10
    spec["greens"]["tree_covers"] = []
    assert all(props["rule"] != "green" for _, props in run(spec, layers, rules))


def test_cover_allowlist_is_not_a_substring_or_a_source_id():
    layers, rules, spec = fixture()
    for bad in ("woodland", [None], [""]):
        spec["greens"]["tree_covers"] = bad
        with pytest.raises(ValueError, match="tree_covers"):
            run(spec, layers, rules)
