from collections import Counter
import unittest

from shapely.geometry import box

from twinview_compile.atrium import Frame, glazed_door_leaves
from twinview_compile.entry_transitions import resolve
from twinview_compile.forecourt import edge_faces
from twinview_compile.mesh import Part


class GroundDetailTest(unittest.TestCase):
    def test_tread_has_a_real_inward_bevel_with_unchanged_envelope(self):
        spec=dict(id='C', kind='steps', building='B', facing='W', width_form='A',
                  threshold_form='E', material='stone', count=1, rise_m=.145,
                  run_m=.4, landing_m=.5, approach_blend_m=1., nosing_m=.025)
        forms={'A':('B',box(2,-1,2.4,1)),'E':('B',box(2.9,-1,3,1))}
        profile=resolve([spec],forms)['C']
        positions,normals,*_=profile.pieces(0.).arrays()
        self.assertAlmostEqual(positions[:,0].min(),2.)
        self.assertAlmostEqual(positions[:,0].max(),2.9)
        self.assertEqual(tuple(positions.min(axis=0)[1:]),(-1.,0.))
        self.assertEqual(tuple(positions.max(axis=0)[1:]),(1.,.145))
        self.assertTrue(((normals[:,0]<-.4)&(normals[:,2]>.85)).any())
        self.assertFalse(((positions[:,0]<2.00001)&(positions[:,2]==.145)).any())
        with self.assertRaises(ValueError):
            resolve([dict(spec,nosing_m=.145)],forms)

    def test_glazed_leaves_keep_four_distinct_panels_and_no_new_footprint(self):
        metal, panes = Part('metal'), Part('glass')
        glazed_door_leaves(Frame('W'), metal, panes, -.14, -.03, 0., 5., 6.2, .012, .035)
        pane_sides = Counter(v for _, v, _ in panes.positions)
        self.assertEqual(len(pane_sides), 8)
        for x, y, z in metal.positions + panes.positions:
            self.assertTrue(-.14 <= x <= -.03 and -3.1 < y < 3.1 and 5. <= z <= 8.1)
        with self.assertRaises(ValueError):
            glazed_door_leaves(Frame('W'), metal, panes, -.14, -.03, 0., 5., 6.2, .12, .035)

    def test_edging_lies_inside_only_near_mapped_verge_and_keeps_road_gap(self):
        plaza = box(0, 0, 10, 10).difference(box(3, -1, 7, 3))
        spec = dict(width_m=.12, contact_m=.6, material='trim')
        [(material, edge, lift)] = list(edge_faces(plaza, [box(-4, 0, -.25, 10)], spec))
        self.assertEqual((material, lift), ('trim', .155))
        self.assertTrue(plaza.covers(edge))
        self.assertFalse(edge.intersects(box(3, 0, 7, 2)))
        self.assertLessEqual(edge.bounds[2], .12 + 1e-8)
        self.assertEqual(list(edge_faces(plaza, [box(-4, 0, -2, 10)], spec)), [])


if __name__ == '__main__':
    unittest.main()
