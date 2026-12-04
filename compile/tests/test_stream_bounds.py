"""Chunk bounds are independent of the ownership cell and decoded conservatively."""
import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np

from twinview_compile.pack import COARSE, Instance, Section, load_pack, mesh_from, read_packed_section, write
from twinview_compile.mesh import Part, box


class StreamBoundsTest(unittest.TestCase):
    def test_manifest_covers_quantized_instances_beyond_cell_and_rotated_crown(self):
        part = Part('limestone')
        box(part, -2., -1., .15, 70., 2., 8.)
        crown = Part('foliage')
        box(crown, -4., -4., 8., 4., 4., 14.)
        with TemporaryDirectory() as temp:
            root = Path(temp)
            mat = {'materials':[{'pattern':{'kind':'stone'}},{'pattern':{'kind':'foliage'}}]}
            p = Section([mesh_from(crown, 1, palette=True)], [])
            sec = Section([mesh_from(part, 0)], [
                Instance(1, 127.75, 12., 24.125, math.pi/5, building=0),
                Instance(0, 128., 0., 0., 0.),
            ])
            eager = Section(sec.meshes,[Instance(1,127.,12.,24.,building=0,flags=COARSE)])
            building_only = Section(sec.meshes,[sec.instances[0]])
            args = (mat, p, eager, [('0_0', (0, 0, 128, 128), [0], sec, {'vegetation','building','ground'}),
                ('1_0',(128,0,256,128),[0],building_only,{'building'})])
            write(root, *args)
            manifest,pack = load_pack(root)
            desc = manifest['chunks'][0]
            self.assertEqual(desc['content'], ['building','ground','vegetation'])
            self.assertEqual(desc['bounds'], [0, 0, 128, 128])
            self.assertNotIn('geometric_error_m',desc)
            e = desc['canonical_building_error_m']['0']
            self.assertGreater(e,math.dist((0,0,0),(72,3,8)))
            self.assertEqual(manifest['chunks'][1]['geometric_error_m'],e)
            self.assertGreater(desc['bounds_m'][3],180.)
            # The GPU's camera-facing foliage proxy extends sqrt(4^2+4^2)
            # past its centre where the raw palette only extends four metres.
            self.assertLess(desc['bounds_m'][1], -math.sqrt(32))
            self.assertGreater(desc['bounds_m'][4], 52.)
            self.assertGreaterEqual(desc['bounds_m'][5], 32.125)
            meshes,v,_,inst = read_packed_section(pack, desc)
            scale=meshes[0][4]
            qz,qw=inst[0][5:7]
            yaw=2*math.atan2(qz,qw)
            c,s=math.cos(yaw),math.sin(yaw)
            xyz=v['p']*scale @ np.array([[c,s,0],[-s,c,0],[0,0,1]]) + inst[0][:3]
            self.assertTrue(np.all(xyz>=desc['bounds_m'][:3]))
            self.assertTrue(np.all(xyz<=desc['bounds_m'][3:]))
            write(root, *args)
            self.assertEqual(load_pack(root),(manifest,pack))


if __name__ == '__main__':
    unittest.main()
