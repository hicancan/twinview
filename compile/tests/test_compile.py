import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from shapely.geometry import box, mapping

from twinview_compile.compiler import compile_scene
from twinview_compile.pack import load_pack, read_packed_section


class KernelTest(unittest.TestCase):
    def test_author_only_scene_is_reproducible_and_labels_are_metadata(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            data = root / 'scene'
            def put(rel, payload):
                path = data / rel
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(json.dumps(payload), encoding='utf-8')

            put('vocabulary/materials.json', {'grass': {'base_color': '#78915A', 'metallic': 0,
                                                        'roughness': .8, 'pattern': {'kind': 'grass'}}})
            put('vocabulary/components.json', {})
            put('landscape/ground.json', {'order': ['greens'], 'layers': {'greens': 'grass'}, 'ways': {}})
            put('landscape/trees.geojson', {'type': 'FeatureCollection', 'features': []})
            geom = mapping(box(0, 0, 200, 120))
            shape = {'type': 'Feature', 'geometry': geom, 'properties': {'id': 'area', 'name': 'Park'}}
            layers = dict(campuses=[shape], greens=[shape], buildings=[], entrances=[], rooms=[],
                          floor_plates=[], cores=[], ways=[], waters=[], sports=[], surfaces=[],
                          context_buildings=[], landscape_exclusions=[])
            args = dict(source=data, layers=layers, forms=[], origin=[0, 0], crs='EPSG:3857',
                        local=lambda g: g, to_wgs=lambda x,y: (x/110000., y/110000.), site_margin_m=0)
            compile_scene(**args, out=root/'one', labels=False)
            compile_scene(**args, out=root/'two')
            compile_scene(**args, out=root/'baked', baked_ground_light=True)
            a, pack = load_pack(root/'one')
            b, packed = load_pack(root/'two')
            baked, baked_packed = load_pack(root/'baked')
            self.assertNotIn('baked_ground_light', b)
            self.assertEqual(baked.pop('baked_ground_light')['size'], [50, 30])
            self.assertEqual(baked, b)
            self.assertEqual(baked_packed, packed)
            self.assertEqual(bytes(pack), bytes(packed))
            self.assertEqual(a, {k:v for k,v in b.items() if k != 'labels'})
            self.assertEqual([(r['text'],r['kind']) for r in b['labels']], [('Park', 'green')])
            self.assertTrue(len(read_packed_section(pack, a['eager'])[3]))


if __name__ == '__main__':
    unittest.main()
