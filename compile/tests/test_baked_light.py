import math
import unittest

import numpy as np
from shapely.geometry import Polygon, box

from twinview_compile.baked_light import AZIMUTHS, RADIUS_M, bake_ground


def pixels(field):
    w, h = field['size']
    return np.frombuffer(bytes.fromhex(field['rg8_hex']), dtype=np.uint8).reshape(h, w, 2)


def exact_block_visibility(x, y, bounds, top):
    """Independent analytic AABB-ray intersections for a flat fixture."""
    west, south, east, north = bounds
    total = 0.
    for i in range(AZIMUTHS):
        angle = i * math.tau / AZIMUTHS
        near, far = .18, RADIUS_M
        for p, v, lo, hi in ((x, math.cos(angle), west, east),
                             (y, math.sin(angle), south, north)):
            if abs(v) < 1e-10:
                if not lo <= p <= hi:
                    near, far = 1., 0.
            else:
                ts = sorted(((lo - p) / v, (hi - p) / v))
                near, far = max(near, ts[0]), min(far, ts[1])
        total += 1. if near > far else 1. / (1. + ((top - .18) / near) ** 2)
    return total / AZIMUTHS


class GroundBakeTests(unittest.TestCase):
    def test_empty_flat_scene_is_fully_visible_and_constant_grade(self):
        field = bake_ground((0, 0, 12, 8), [], lambda x, y: -3.5)
        self.assertEqual(field['size'], [3, 2])
        self.assertEqual(field['bounds_m'], [0., 0., 12., 8.])
        self.assertEqual(field['grade_m'], [-3.5, -3.5])
        np.testing.assert_array_equal(pixels(field), np.broadcast_to([255, 0], (2, 3, 2)))

    def test_halo_obstacle_and_raster_error_against_analytic_fixture(self):
        bounds = (24, -12, 40, 12)
        field = bake_ground((0, -16, 24, 16), [(box(*bounds), 16.)], lambda x, y: 0.)
        texels = pixels(field)[..., 0] / 255.
        analytical = np.array([[exact_block_visibility(2 + 4*i, -14 + 4*j, bounds, 16.)
                                for i in range(6)] for j in range(8)])
        error = np.abs(texels - analytical)
        self.assertLess(float(error.mean()), .043)
        self.assertLess(float(error.max()), .13)
        self.assertLess(float(texels[3, -1]), .80)
        self.assertGreater(float(texels[3, 0]), .94)
        field_beyond_radius = bake_ground((0, -16, 24, 16),
                                         [(box(160, -12, 180, 12), 50.)], lambda x, y: 0.)
        self.assertTrue(np.all(pixels(field_beyond_radius)[..., 0] == 255))

    def test_holes_remain_open_and_overlapping_order_does_not_matter(self):
        block = box(0, 0, 48, 48)
        hollow = Polygon(block.exterior.coords, [box(8, 8, 40, 40).exterior.coords])
        opts = (0, 0, 48, 48)
        a = (hollow, 15.)
        b = (box(-8, 0, 8, 48), 20.)
        self.assertEqual(bake_ground(opts, [a, b], lambda x, y: 0),
                         bake_ground(opts, [b, a], lambda x, y: 0))
        no_courtyard = bake_ground(opts, [(block, 15.)], lambda x, y: 0)
        courtyard = bake_ground(opts, [a], lambda x, y: 0)
        self.assertGreater(pixels(courtyard)[6, 6, 0], pixels(no_courtyard)[6, 6, 0])

    def test_ground_heights_are_bounded_and_quantization_is_at_most_half_a_step(self):
        ground = lambda x, y: x * .02 - y * .01
        field = bake_ground((-640, -320, 640, 320), [], ground)
        self.assertEqual(field['size'], [128, 64])
        self.assertEqual(len(field['rg8_hex']), 128 * 64 * 4)
        lo, hi = field['grade_m']
        reconstructed_grade = lo + (hi - lo) * pixels(field)[..., 1] / 255.
        actual_grade = np.array([[ground(-635+10*i, -315+10*j) for i in range(128)] for j in range(64)])
        self.assertLessEqual(float(np.abs(reconstructed_grade-actual_grade).max()), (hi-lo)/510. + 1e-12)

    def test_invalid_input_is_not_silently_published(self):
        for bounds in ((1, 0, 1, 4), (1, 0, math.inf, 4)):
            with self.assertRaises(ValueError):
                bake_ground(bounds, [], lambda x, y: 0.)
        with self.assertRaises(ValueError):
            bake_ground((0, 0, 2, 2), [], lambda x, y: float('nan'))
