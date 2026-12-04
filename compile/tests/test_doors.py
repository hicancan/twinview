"""The registry may cut one supported wall, not invent a corner or a shell."""
import unittest

from shapely.geometry import box

from twinview_compile import doors
from twinview_compile.building import storeys
from twinview_compile.mesh import Part, walls


class Flat:
    active = True

    def ground(self, x, y):
        return 0.


class DoorTests(unittest.TestCase):
    def setUp(self):
        self.plate = box(0, 0, 10, 10)
        self.room = box(2, 2, 8, 8)

    def row(self, point, room=False, width=1.):
        return {'type': 'Feature', 'geometry': dict(type='Point', coordinates=list(point)),
                'properties': dict(id='c/b/r/door/01' if room else 'c/b/entrance/1/door',
                                   building='c/b', floor='c/b/1', level=1, width_m=width,
                                   inferred=True, source=dict(position='model_note', width='bounded_nominal'),
                                   **({'room': 'c/b/r'} if room else {'entrance': 'c/b/entrance/1'}))}

    def resolve(self, rows, shell=None, terrain=None):
        return doors.resolve(rows, records={'c/b': {'properties':{'height_m': 3.6, 'levels': 1,
                                                                  'storey_heights_m': [3.6]}}},
                             rooms=[('c/b/r', 'c/b/1', self.room)], plates={'c/b/1': self.plate},
                             footprints={'c/b': self.plate}, masses={'c/b': [(shell if shell is not None else self.plate,0.,3.6)]},
                             bases={'c/b':0.}, terrain=terrain or Flat(), local=lambda g:g, storeys=storeys)

    def test_exact_disjoint_room_and_exterior_spans(self):
        rows, held = self.resolve([self.row((4,2), room=True, width=.55), self.row((5,0))])
        self.assertFalse(held)
        exterior, interior = rows
        self.assertEqual(exterior['span'], [[4.5,0.],[5.5,0.]])
        self.assertAlmostEqual(interior['span'][1][0] - interior['span'][0][0], .55)
        self.assertEqual(interior['anchor'], [4,2])
        self.assertEqual(interior['base_m'], 0.)
        self.assertTrue(interior['inferred'])

    def test_corner_wrong_face_or_grade_never_creates_an_exterior_span(self):
        outside = self.row((5,0))
        for altered, shell, terrain, expected in [
            (self.row((0,0)), None, None, 'no_unique_centered_wall'),
            (outside, box(0, .66, 10, 10), None, 'plate_footprint_or_shell_disagree'),
            (outside, None, type('High', (Flat,), {'ground': lambda *_: .367})(),
             'no_supported_grade_at_threshold'),
        ]:
            with self.subTest(expected=expected):
                rows, held = self.resolve([altered], shell=shell, terrain=terrain)
                self.assertFalse(rows)
                self.assertEqual(list(held.values()), [expected])

    def test_malformed_nominal_exterior_width_is_rejected_before_geometry(self):
        for width in (None, '1.8', True, float('nan')):
            with self.subTest(width=width):
                f = self.row((5, 0))
                f['properties'].update(width_m=width, height_m=2.4, leaves=2)
                f['properties']['source']['width'] = 'owner_nominal_double_leaf'
                with self.assertRaisesRegex(ValueError, 'dimensions'):
                    self.resolve([f])

    def test_exact_wall_cut_and_competing_solid_retain_original(self):
        row = self.resolve([self.row((5,0))])[0][0]
        part = Part('wall')
        walls(part, self.plate, 0., 3.6)
        result = doors.cut_exterior({'wall':part}, row, 0.)['wall']
        self.assertEqual(len(part), 8)
        frame = doors._parts_at(result, row, 0.)
        # Test positive-area obstruction, not a vertex falling on an edge.
        planes = doors._planes(1., 2.08, .30)
        for i in range(0, len(frame), 3):
            self.assertFalse(doors._has_area(doors._inside(frame[i:i+3], planes)))
        obstructing = Part('wall')
        walls(obstructing, box(4.9, .16, 5.1, .25), 0., 2.3)
        self.assertIsNone(doors.cut_exterior({'wall':part,'obstruction':obstructing}, row, 0.))
        self.assertEqual(len(part), 8)

    def test_reject_unowned_duplicate_and_too_close_frame(self):
        ok = self.row((4.,2.), room=True)
        with self.assertRaisesRegex(ValueError, 'invalid door identity'):
            self.resolve([ok, ok])
        near_edge = self.row((2.49,2.), room=True)
        resolved, held = self.resolve([near_edge])
        self.assertFalse(resolved)
        self.assertEqual(list(held.values()), ['no_unique_centered_wall'])
