"""Deterministic manifest anchors on authored lines and inside named areas."""
from collections import defaultdict
from dataclasses import dataclass
from math import floor, isfinite
from unicodedata import normalize

from pyproj import Geod
from shapely import get_parts, line_merge, union_all
from shapely.geometry import LineString, shape

_GEODESIC = Geod(ellps='WGS84')
ARTERIALS = frozenset(('motorway', 'trunk', 'primary', 'secondary'))
ORDINARY_WAYS = frozenset(('tertiary', 'residential', 'unclassified', 'living_street'))
WAY_SPACING_M = 180.
WAY_MIN_M = 60.
NEAR_WAY_DUPLICATE_M = 60.
AREAS = (
    ('waters', 'water', 2_500.),
    ('greens', 'green', 10_000.),
    ('sports', 'sport', 5_000.),
    ('surfaces', 'surface', 5_000.),
    ('context_buildings', 'context', 5_000.),
)
LARGE_WATER_M2 = 10_000.


def _name(feature):
    name = feature['properties'].get('name')
    return normalize('NFC', ' '.join(name.split())) if isinstance(name, str) else ''


def _shape(feature, local):
    if (geometry := feature.get('geometry')) is not None:
        return local(shape(geometry))
    return None


def _xy(line):
    # Geometry may be delivered in either traversal direction. Normalize the
    # ordering without moving any vertex, including along curved paths.
    coords = tuple(line.coords)
    return min(coords, coords[::-1])


def _position(point, to_wgs, ground):
    lon, lat = to_wgs(point.x, point.y)
    z = ground(point.x, point.y)
    if not all(isfinite(x) for x in (lon, lat, z)):
        raise ValueError('label position must have three finite coordinates')
    return [round(lon, 7), round(lat, 7), round(z, 3)]


def _bearing(line, d, to_wgs):
    h = min(4., line.length / 4.)
    a = line.interpolate(max(0., d - h))
    b = line.interpolate(min(line.length, d + h))
    azimuth, _, _ = _GEODESIC.inv(*to_wgs(a.x, a.y), *to_wgs(b.x, b.y))
    return round(azimuth % 360., 1) % 360.


@dataclass(frozen=True)
class _Chain:
    line: LineString
    tier: int

    def key(self):
        return self.tier, -self.line.length, _xy(self.line)


def _ways(features, local, to_wgs, ground):
    groups = defaultdict(list)
    for f in features:
        if not (text := _name(f)):
            continue
        geometry = _shape(f, local)
        if geometry is None or geometry.is_empty:
            continue
        kind = f['properties'].get('kind')
        tier = 1 if kind in ARTERIALS else 2 if kind in ORDINARY_WAYS else 3
        groups[text].extend((_xy(part), tier) for part in get_parts(geometry)
                            if isinstance(part, LineString) and part.length > 0.)

    for text in sorted(groups):
        sources = [(LineString(coords), tier) for coords, tier in sorted(groups[text])]
        # Stitch authored fragments before checking the short-way threshold.
        # Noding also removes coincident duplicate edges. Keep genuinely
        # disconnected parts separate and never invent a connector.
        merged = line_merge(union_all([source for source, _ in sources]))
        chains = []
        for line in get_parts(merged):
            if not isinstance(line, LineString) or line.length < WAY_MIN_M:
                continue
            canonical = LineString(_xy(line))
            tier = min((tier for source, tier in sources
                        if source.intersection(canonical).length > .01), default=3)
            chains.append(_Chain(canonical, tier))

        accepted = []
        for chain in sorted(chains, key=_Chain.key):
            length = chain.line.length
            count = max(1, floor(length / WAY_SPACING_M + .5))
            points = []
            for i in range(count):
                d = (i + .5) * length / count
                point = chain.line.interpolate(d)
                if any(point.distance(other) < NEAR_WAY_DUPLICATE_M for other in accepted):
                    continue
                points.append(point)
                yield {'text': text, 'kind': 'way', 'at': _position(point, to_wgs, ground),
                       'tier': chain.tier, 'bearing': _bearing(chain.line, d, to_wgs)}
            # Compare across distinct chains only. A curved chain can have
            # successive anchors close in plan but far apart along its length.
            accepted.extend(points)


def build_labels(layers, *, local, to_wgs, land_height, water_height):
    """Derive labels from the permitted author layers, never buildings or POIs."""
    labels = list(_ways(layers.get('ways', ()), local, to_wgs, land_height))
    for name, kind, tier_two_area in AREAS:
        for feature in layers.get(name, ()):
            if not (text := _name(feature)):
                continue
            geometry = _shape(feature, local)
            if geometry is None:
                continue
            parts = [p for p in get_parts(geometry) if p.geom_type == 'Polygon' and p.area > 0.]
            if not parts:
                continue
            largest = min(parts, key=lambda p: (-p.area, p.wkb))
            point = largest.representative_point()
            area = sum(p.area for p in parts)
            tier = 1 if kind == 'water' and area >= LARGE_WATER_M2 else 2 if area >= tier_two_area else 3
            z = water_height if kind == 'water' else land_height
            labels.append({'text': text, 'kind': kind, 'at': _position(point, to_wgs, z), 'tier': tier})
    ordered = sorted(labels, key=lambda d: (d['tier'], d['kind'], d['text'], d['at'], d.get('bearing', -1.)))
    return [item for i, item in enumerate(ordered) if i == 0 or item != ordered[i - 1]]
