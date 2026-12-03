import unittest

from pyproj import Transformer
from shapely.geometry import Polygon, box, mapping, shape

from twinview_compile.labels import build_labels

INVERSE = Transformer.from_crs(3857, 4326, always_xy=True).transform
FORWARD = Transformer.from_crs(4326, 3857, always_xy=True).transform


def feature(name, geometry, kind=None):
    if isinstance(geometry, list):
        geometry = {'type': 'LineString', 'coordinates': geometry}
    else:
        geometry = mapping(geometry)
    return {'type': 'Feature', 'geometry': geometry, 'properties': {'name': name, 'kind': kind}}


def labels(layers):
    return build_labels(layers, local=lambda g: g, to_wgs=INVERSE,
                        land_height=lambda x, y: 4 + .01*x, water_height=lambda x, y: -17)


class LabelTest(unittest.TestCase):
    def test_joins_short_pieces_and_preserves_successive_anchors(self):
        main = [feature('Main', [(x, 0), (x+30, 0)], 'secondary') for x in range(0, 360, 30)]
        traffic = feature('Main', [(360, 5), (0, 5)], 'secondary')
        local = feature('Quadrangle', [(0, 60), (59, 60)], 'footway')
        ways = [*main, traffic, local]
        records = labels({'ways': ways})
        self.assertEqual(records, labels({'ways': list(reversed(ways))}))
        self.assertEqual([p['text'] for p in records], ['Main', 'Main'])
        for entry, x in zip(records, (90., 270.), strict=True):
            self.assertEqual((entry['kind'], entry['tier'], entry['bearing']), ('way', 1, 90.))
            east, north = FORWARD(*entry['at'][:2])
            self.assertAlmostEqual(east, x, delta=.02)
            self.assertAlmostEqual(north, 0., delta=.02)
            self.assertAlmostEqual(entry['at'][2], 4 + .01*x)

    def test_hairpin_keeps_both_anchors_on_the_same_chain(self):
        way = feature('Path', [(0, 0), (172, 0), (172, 10), (0, 10)], 'footway')
        records = labels({'ways': [way]})
        self.assertEqual(len(records), 2)
        self.assertEqual({r['bearing'] for r in records}, {90., 270.})
        self.assertTrue(all(r['tier'] == 3 for r in records))

    def test_named_polygons_are_inside_and_use_the_correct_datum(self):
        water = box(0, 0, 140, 120)
        green = Polygon(box(200, 0, 260, 50).exterior.coords,
                        [box(214, 5, 245, 45).exterior.coords])
        context = box(300, 0, 390, 80)
        dataset = {'waters': [feature('Lake', water)], 'greens': [feature('Hill', green)],
                   'surfaces': [feature('Institution', context)],
                   'context_buildings': [feature('Neighbor Hall', context)],
                   'buildings': [feature('Omitted Campus Building', context)]}
        got = {entry['text']: entry for entry in labels(dataset)}
        self.assertEqual(set(got), {'Lake', 'Hill', 'Institution', 'Neighbor Hall'})
        self.assertEqual((got['Lake']['tier'], got['Lake']['at'][2]), (1, -17.))
        self.assertEqual((got['Hill']['tier'], got['Hill']['kind']), (3, 'green'))
        self.assertEqual(got['Institution']['tier'], 2)
        from shapely.geometry import Point
        for name, geom in [('Lake', water), ('Hill', green), ('Institution', context)]:
            anchor = got[name]
            self.assertNotIn('bearing', anchor)
            self.assertTrue(geom.contains(Point(*FORWARD(*anchor['at'][:2]))))


if __name__ == '__main__':
    unittest.main()
