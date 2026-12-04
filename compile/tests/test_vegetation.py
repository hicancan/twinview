import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from shapely.geometry import LineString, Point, box, mapping, shape

from twinview_compile.compiler import compile_scene
from twinview_compile.pack import load_pack, read_packed_section
from twinview_compile.vegetation import metric, vegetation_rows
from twinview_compile.vegetation_osm import inventory


def feature(ident, kind, geom, **tags):
    return {'type': 'Feature', 'geometry': mapping(geom), 'properties': {
        'id': ident, 'kind': kind, 'tags': tags,
        'source': {'provider': 'OpenStreetMap', 'id': ident, 'license': 'ODbL-1.0'},
    }}


def landscape(campus):
    return {k: [] for k in ('buildings', 'entrances', 'rooms', 'floor_plates', 'cores', 'ways',
                            'waters', 'sports', 'surfaces', 'context_buildings', 'landscape_exclusions')} | {
        'campuses': [feature('campus', 'land', campus)], 'greens': [feature('green', 'land', campus)],
    }


class VegetationTest(unittest.TestCase):
    def test_generated_rows_and_woods_do_not_claim_individual_observations(self):
        campus = box(0, 0, 160, 125)
        b = box(63, 48, 84, 67)
        data = landscape(campus)
        data['buildings'] = [feature('building', 'building', b)]
        src = [
            feature('osm/node/1', 'tree', Point(15.11235, 15.2789), height='11 m', diameter_crown='4.3'),
            feature('osm/node/2', 'tree', Point(67, 52), species='Ginkgo biloba'),
            feature('osm/node/3', 'tree', Point(164, 122), genus='Salix'),
            feature('osm/way/4', 'tree_row', LineString([(18, 20), (93, 20)]), genus='Salix'),
            feature('osm/relation/5', 'wood', box(40, 25, 110, 99).difference(box(90, 42, 98, 71))),
        ]
        args = (data, lambda g:g, {'ways': {}}, {}, campus)
        rows, report = vegetation_rows(src, *args)
        reversed_rows, reversed_report = vegetation_rows(reversed(src), *args)
        self.assertEqual(report, reversed_report)
        self.assertEqual([(p.wkt, q) for p,q in rows], [(p.wkt,q) for p,q in reversed_rows])
        self.assertEqual(report['mapped_points'], 1)
        self.assertGreater(report['derived_positions'], 12)
        self.assertEqual(len(report['held_sources']), 2)
        self.assertTrue(all(not b.buffer(3).contains(p) for p,_ in rows))
        self.assertTrue(all(t['source_geometry_distance_m'] < .0001 for t in report['placements']))
        measured = report['placements'][0]
        self.assertEqual(measured['species_basis'], 'generic_broadleaf')
        self.assertEqual((measured['height_m'], measured['crown_m']), (12, 4))
        self.assertEqual(measured['height_class_error_m'], 1)
        self.assertEqual(measured['crown_class_error_m'], -.3)
        self.assertEqual(rows[0][0], Point(15.11235, 15.2789))

    def test_authored_basis_and_meter_parsing(self):
        for invalid in ('10 ft', '3-4', '10,0', float('inf'), 0, True):
            self.assertIsNone(metric(invalid))
        data = landscape(box(0, 0, 80, 80))
        f = feature('osm/node/9', 'tree', Point(45, 55), genus='Ginkgo')
        args = (data, lambda g:g, {'ways': {}}, {}, box(0, 0, 80, 80))
        self.assertEqual(vegetation_rows([f], *args)[1]['placements'][0]['species'], 'ginkgo')
        with self.assertRaisesRegex(ValueError, 'duplicate'):
            vegetation_rows([f, f], *args)
        f['properties']['source']['license'] = 'wrong'
        with self.assertRaisesRegex(ValueError, 'OpenStreetMap provenance'):
            vegetation_rows([f], *args)

    def test_osm_multipolygon_hole_and_unsupported_pitch(self):
        xml = """<osm><bounds minlon="0" minlat="0" maxlon="9" maxlat="9"/>
          <node id="1" lon="0" lat="0"/><node id="2" lon="9" lat="0"/>
          <node id="3" lon="9" lat="9"/><node id="4" lon="0" lat="9"/>
          <node id="10" lon="2" lat="2"/><node id="11" lon="4" lat="2"/>
          <node id="12" lon="4" lat="4"/><node id="13" lon="2" lat="4"/>
          <way id="91"><nd ref="1"/><nd ref="2"/><nd ref="3"/></way>
          <way id="92"><nd ref="3"/><nd ref="4"/><nd ref="1"/></way>
          <way id="93"><nd ref="10"/><nd ref="11"/><nd ref="12"/><nd ref="13"/><nd ref="10"/></way>
          <relation id="70"><member type="way" ref="91" role="outer"/>
             <member type="way" ref="92" role="outer"/><member type="way" ref="93" role="inner"/>
             <tag k="natural" v="wood"/><tag k="type" v="multipolygon"/></relation>
          <relation id="71"><tag k="natural" v="wood"/><tag k="leisure" v="pitch"/></relation>
        </osm>"""
        with TemporaryDirectory() as temp:
            path = Path(temp) / 'input.osm'
            path.write_text(xml)
            result = inventory(path)
        self.assertEqual(len(result['features']), 1)
        self.assertEqual(shape(result['features'][0]['geometry']).area, 77)
        self.assertEqual(result['properties']['held'][0]['id'], 'osm/relation/71')

    def test_even_a_unique_mapped_tree_uses_shared_instance_path(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            data = root / 'scene'
            def put(rel, value):
                path = data / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(value), encoding='utf8')
            def mat(color, kind):
                return {'base_color': color, 'metallic': 0, 'roughness': .8, 'pattern': {'kind':kind}}
            put('vocabulary/materials.json', {'grass': mat('#78915A', 'grass'), 'bark': mat('#604529', 'bark'),
                                             'leaves': mat('#426633', 'foliage')})
            put('vocabulary/components.json', {'tree-camphor': {
                'generator': 'tree', 'materials': {'trunk':'bark','crown':'leaves'}, 'defaults': {},
            }})
            put('landscape/ground.json', {'order': ['greens'], 'layers': {'greens': 'grass'}, 'ways': {}})
            put('landscape/trees.geojson', {'type': 'FeatureCollection', 'features': []})
            pt = Point(55.12345, 55.11894)
            put('landscape/vegetation.geojson', {'type':'FeatureCollection',
                                                'features':[feature('osm/node/8','tree',pt)]})
            scene = landscape(box(0, 0, 200, 120))
            args = dict(source=data, layers=scene, forms=[], origin=[0,0], crs='EPSG:3857',
                        local=lambda g:g, to_wgs=lambda x,y:(x/110000,y/110000), site_margin_m=0,
                        labels=False)
            compile_scene(**args, out=root/'one', world_report=root/'report.json')
            compile_scene(**args, out=root/'two')
            a, p = load_pack(root/'one')
            b, q = load_pack(root/'two')
            self.assertEqual((a,bytes(p)), (b,bytes(q)))
            self.assertEqual(a['attributions'][0]['license'], 'ODbL-1.0')
            self.assertEqual(a['palette']['count'], 2)
            self.assertEqual(len(a['chunks']), 1)
            instances = read_packed_section(p,a['chunks'][0])[3]
            self.assertEqual({i[7] for i in instances}, {0,1})
            self.assertTrue(all(Point(i[0], i[1]).distance(pt) < .00001 for i in instances))
            report = json.loads((root/'report.json').read_text())['vegetation']
            self.assertEqual(report['mapped_points'], 1)
            self.assertEqual(report['illustrative_count'], 0)


if __name__ == '__main__':
    unittest.main()
