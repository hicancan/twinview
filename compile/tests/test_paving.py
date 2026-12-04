import numpy as np
import unittest
from shapely import union_all
from shapely.geometry import GeometryCollection, Polygon, box

from twinview_compile.ground import tiles
from twinview_compile.paving import Zone, partition
from twinview_compile.terrain import Terrain

POLICY = dict(field_material='field', inlay_material='joint', zone_priority=['entry', 'court'])


class PavingTests(unittest.TestCase):
    def test_exclusive_paving_keeps_material_holes_and_order(self):
        # Concave apron, excluded drive, clipped grass and a neighbouring forecourt.
        boundary = box(0, 0, 5, 6).difference(box(4, 3, 5, 5))
        apron = Zone('door', 'entry', boundary, box(-1, 2.95, 9, 3.05))
        court = Zone('hall', 'court', box(3, 2, 8, 6), box(4, 0, 4.15, 9))
        reserve = union_all([box(2, 0, 2.75, 6), box(6, 3, 6.5, 3.5)])
        s = partition([court, apron], reserve, POLICY)
        other = partition([apron, court], reserve, POLICY)
        assert other.faces == s.faces
        expected = apron.boundary.union(court.boundary).difference(reserve)
        self.assertAlmostEqual(expected.symmetric_difference(s.footprint).area, 0., places=8)
        self.assertAlmostEqual(sum(s.contributions.values()), expected.area, places=8)
        self.assertAlmostEqual(s.contributions['door'], boundary.difference(reserve).area, places=8)
        assert all(p.intersection(reserve).area < 1e-10 and z == 0. for _,p,z in s.faces)
        self.assertAlmostEqual(sum(p.area for _,p,_ in s.faces), s.footprint.area, places=8)
        seen = union_all([p for m,p,z in s.faces if m=='joint'])
        assert seen.intersection(court.inlay.intersection(apron.boundary).difference(apron.inlay)).area < 1e-10


    def test_invalid_duplicate_or_missing_semantics_are_rejected(self):
        z = Zone('z', 'unknown', box(0, 0, 1, 1), GeometryCollection())
        with self.assertRaisesRegex(ValueError, 'unranked'):
            partition([z], GeometryCollection(), POLICY)
        with self.assertRaisesRegex(ValueError, 'duplicate'):
            partition([z,z], GeometryCollection(), POLICY)


    def test_real_grade_shared_seams_tile_border_and_negative_space(self):
        domain = box(240, 3, 272, 20)
        ground = Terrain({(230.,0.):1.,(280.,0.):3.,(230.,30.):3.,(280.,30.):6.,(256.,11.):4.})
        # A real mapped crossing reserved to a different ground owner.
        road = box(245,3,246,20)
        zone = Zone('x', 'entry', box(242,5,269,17), box(240,10,270,10.12))
        s = partition([zone], road, POLICY)
        compiled = tiles([('grass',domain,0),('paint',box(243,6,244,7),.005)],
                         domain.bounds, terrain=ground, exact_paving=s, road_footprint=road,
                         linework={('paint', .005)})
        tris = {}
        for cell, parts in compiled.items():
            for m, part in parts.items():
                xyz = np.array(part.positions).reshape(-1,3,3)
                if m != 'paint':
                    np.testing.assert_allclose(xyz[:,:,2].ravel(),[ground.ground(x,y)
                        for x,y in xyz[:,:,:2].reshape(-1,2)],rtol=0.,atol=1e-8)
                tris.setdefault(m,[]).extend(Polygon(t[:,:2]) for t in xyz)
        assert {'grass','paint','field','joint'} == set(tris)
        masks = {m:union_all(t) for m,t in tris.items()}
        for m in ('grass','field','joint'):
            self.assertAlmostEqual(sum(t.area for t in tris[m]), masks[m].area, places=8)
            assert masks[m].intersection(road).area < 1e-8
        assert masks['grass'].intersection(s.footprint).area < 1e-8
        assert masks['field'].intersection(masks['joint']).area < 1e-8
        assert masks['field'].union(masks['joint']).symmetric_difference(s.footprint).area < 1e-8
        self.assertAlmostEqual(masks['paint'].area, 1., places=8)


    def test_tiny_ground_island_between_owner_masks_is_not_dropped(self):
        domain = box(0,0,4,1)
        island = box(2,0,2.1,1)
        mask = box(1,0,3,1).difference(island)
        soup = tiles([('grass',domain,0.)],domain.bounds,road_footprint=mask)
        xyz = np.array(soup[0,0]['grass'].positions).reshape(-1,3,3)
        area = union_all([Polygon(v[:,:2]) for v in xyz])
        assert island.difference(area).area < 1e-7
        assert area.symmetric_difference(domain.difference(mask)).area < 1e-7
