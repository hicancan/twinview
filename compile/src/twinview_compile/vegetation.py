"""Place evidence-linked vegetation without making survey claims for generated trees."""
from __future__ import annotations

from collections import Counter
import hashlib
import math
import random
import re
import struct

from shapely.geometry import Point, shape

from .planting import Spacing, TREE_SIZES, planting_zones

ATTRIBUTION = '© OpenStreetMap contributors'
OSM_COPYRIGHT = 'https://www.openstreetmap.org/copyright'
OSM_ID = re.compile(r'osm/(node|way|relation)/[1-9][0-9]*')
HEIGHT_CLASSES = (3, 6, 9, 12, 16, 20)
CROWN_CLASSES = (2, 4, 6, 8, 11, 14)
DEFAULT_CLEARANCES = {'building_clearance_m': 3.0, 'water_clearance_m': 1.3,
                      'way_clearance_m': 0.8, 'minimum_spacing_m': 5.9}
PROFILES = {'cinnamomum': 'camphor', 'ginkgo': 'ginkgo', 'salix': 'willow'}
FORM_TYPES = {'tree': {'Point'}, 'tree_row': {'LineString', 'MultiLineString'},
              'wood': {'Polygon', 'MultiPolygon'}}
MAX_GRID_POINTS = 100_000


def metric(value):
    """Only a bounded, explicit SI number is treated as an upstream dimension."""
    if isinstance(value, str):
        m = re.fullmatch(r'\s*([0-9]+(?:\.[0-9]+)?)\s*(?:m)?\s*', value)
        if not m:
            return None
        value = float(m[1])
    return float(value) if type(value) in (int, float) and math.isfinite(value) and 1 <= value <= 45 else None


def _genus(tags):
    for key in ('genus', 'species'):
        v = tags.get(key, '')
        if isinstance(v, str) and v.strip():
            return v.lower().split()[0]
    return None


def _profile(tags):
    genus = _genus(tags)
    # Generic geometry is not a botanical identification. An unrecognized
    # taxon keeps the raw upstream value but only gets a neutral broadleaf mesh.
    name = PROFILES.get(genus, 'camphor')
    hm = metric(tags.get('height'))
    cm = metric(tags.get('diameter_crown'))
    typical = TREE_SIZES[name]
    h = min(HEIGHT_CLASSES, key=lambda v: abs(v - hm)) if hm is not None else typical[0]
    c = min(CROWN_CLASSES, key=lambda v: abs(v - cm)) if cm is not None else typical[1]
    return {
        'species': name, 'height_m': h, 'crown_m': c,
        'species_basis': 'tagged_genus' if genus in PROFILES else 'generic_broadleaf',
        'species_tag': tags.get('species') or tags.get('genus'),
        'height_tag_m': hm, 'crown_tag_m': cm,
        'height_class_error_m': round(h - hm, 3) if hm is not None else None,
        'crown_class_error_m': round(c - cm, 3) if cm is not None else None,
    }


def _rng(key):
    return random.Random(int.from_bytes(hashlib.blake2s(
        key.encode('utf8'), digest_size=8).digest(), 'little'))


def _candidates(kind, geom, ident):
    if kind == 'tree':
        yield geom
    elif kind == 'tree_row':
        for line in getattr(geom, 'geoms', (geom,)):
            count = max(1, math.floor(line.length / 8))
            for i in range(count):
                yield line.interpolate((i + .5) / count, normalized=True)
    else:
        x0, y0, x1, y1 = geom.bounds
        side = 11.0
        i0, j0, i1, j1 = (math.floor(v / side) for v in (x0, y0, x1, y1))
        if (i1 - i0 + 1) * (j1 - j0 + 1) > MAX_GRID_POINTS:
            raise ValueError(f'vegetation footprint too large for one campus: {ident}')
        for i in range(i0, i1 + 1):
            for j in range(j0, j1 + 1):
                gen = _rng(f'{ident}/{i}/{j}')
                p = Point((i + gen.uniform(.17, .83)) * side, (j + gen.uniform(.17, .83)) * side)
                if geom.contains(p):
                    yield p


def _parts(geom, wanted):
    if geom.geom_type in wanted:
        yield geom
    elif hasattr(geom, 'geoms'):
        for part in geom.geoms:
            yield from _parts(part, wanted)


def vegetation_rows(features, layers, local, rules, spec, campus, fixed=()):
    """Return render placements and an author receipt; never change source geometry."""
    normalized = {}
    parsed = []
    for feature in features:
        p = feature['properties']
        ident, kind, source = p['id'], p['kind'], p['source']
        if not isinstance(ident, str) or not ident or ident in normalized or kind not in FORM_TYPES:
            raise ValueError(f'invalid or duplicate vegetation id/kind: {ident}/{kind}')
        if not isinstance(source, dict) or not (source.get('provider') and source.get('id') and source.get('license')):
            raise ValueError(f'vegetation has no provenance: {ident}')
        if source['provider'] == 'OpenStreetMap' and (
            not OSM_ID.fullmatch(ident) or source['id'] != ident or source['license'] != 'ODbL-1.0'
        ):
            raise ValueError(f'invalid OpenStreetMap provenance: {ident}')
        g = local(shape(feature['geometry']))
        if g.geom_type not in FORM_TYPES[kind] or g.is_empty or not g.is_valid:
            raise ValueError(f'invalid {kind} geometry: {ident}')
        normalized[ident] = source
        parsed.append((kind, ident, g, p.get('tags') or {}))
    if not parsed:
        return [], {'mapped_points': 0, 'derived_positions': 0, 'held_sources': [], 'placements': []}

    # Unlike the old illustrative planting profile, the optional inventory is
    # scoped by actual evidence envelopes over the whole authored campus.
    safety = {**DEFAULT_CLEARANCES, **{k: v for k, v in spec.items() if k != 'bounds_m'}}
    allowed, _ = planting_zones(layers, local, rules, safety, campus)
    spacing = Spacing(safety['minimum_spacing_m'])
    for point in fixed:
        spacing.add(point)
    seen = Counter()
    held = []
    placed = []
    out = []
    order = {'tree': 0, 'tree_row': 1, 'wood': 2}
    for kind, ident, original, tags in sorted(parsed, key=lambda row: (order[row[0]], row[1])):
        geom = original.intersection(campus)
        if geom.is_empty:
            held.append({'id': ident, 'reason': 'outside_campus'})
            continue
        total = accepted = 0
        base = _profile(tags)
        for part in _parts(geom, FORM_TYPES[kind]):
            for point in _candidates(kind, part, ident):
                total += 1
                if not allowed.covers(point) or spacing.near(point):
                    continue
                accepted += 1
                spacing.add(point)
                basis = 'mapped_point' if kind == 'tree' else f'derived_{kind}'
                seen[basis] += 1
                props = {**base, 'seed': _rng(f'{ident}/{total}').randrange(3), 'rule': basis}
                placed.append((point, props))
                packed_xy = struct.unpack('<ff', struct.pack('<ff', point.x, point.y))
                out.append({'source': normalized[ident], 'rule': basis,
                            'local_xy_m': [round(v, 5) for v in packed_xy],
                            'source_geometry_distance_m': round(original.distance(Point(*packed_xy)), 6),
                            **{k: v for k, v in props.items() if k != 'seed'}})
        if accepted == 0:
            held.append({'id': ident, 'reason': 'no_clear_candidate', 'candidates': total})
    return placed, {
        # Counts of upstream mapped points, not claims of a field survey.
        'mapped_points': seen['mapped_point'],
        'derived_positions': sum(seen.values()) - seen['mapped_point'],
        'held_sources': held,
        'placements': out,
        'attribution': [{'text': ATTRIBUTION, 'url': OSM_COPYRIGHT, 'license': 'ODbL-1.0'}]
            if any(v.get('provider') == 'OpenStreetMap' for v in normalized.values()) else [],
    }
