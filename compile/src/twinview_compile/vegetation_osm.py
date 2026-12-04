"""Normalize a local OSM API XML snapshot to the vegetation author layer."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
from xml.etree import ElementTree as ET

from shapely import union_all
from shapely.geometry import LineString, Point, Polygon, mapping
from shapely.ops import polygonize_full

from .vegetation import ATTRIBUTION, OSM_COPYRIGHT

INTERESTING_TAGS = ('height', 'diameter_crown', 'genus', 'species', 'leaf_type', 'leaf_cycle')
NON_WOOD_USES = {'pitch', 'playground', 'stadium', 'sports_centre'}


def _tags(e):
    return {t.attrib['k']: t.attrib['v'] for t in e.findall('tag')}


def _wood_relation(e, ways):
    rings = {'outer': [], 'inner': []}
    for m in e.findall('member'):
        role = m.get('role')
        if m.get('type') != 'way' or role not in rings or m.get('ref') not in ways:
            raise ValueError('missing or unsupported relation member')
        rings[role].append(LineString(ways[m.attrib['ref']]))

    def polygons(lines):
        poly, cuts, dangles, invalid = polygonize_full(lines)
        if any(not x.is_empty for x in (cuts, dangles, invalid)):
            raise ValueError('incomplete relation boundary')
        return union_all(poly.geoms)

    outer, inner = (polygons(rings[key]) for key in ('outer', 'inner'))
    if outer.is_empty or (not inner.is_empty and not outer.covers(inner)):
        raise ValueError('missing outer or inner outside outer')
    return outer.difference(inner)


def inventory(path, supplements=()):
    data = [Path(p).read_bytes() for p in (path, *supplements)]
    root = ET.fromstring(data[0])
    if root.tag != 'osm':
        raise ValueError('expected an OpenStreetMap API XML map snapshot')
    # Version-sensitive supplements can supply missing ring members. Never
    # silently overwrite a base element with a different survey revision.
    known = {(e.tag, e.get('id')): e for e in root if e.tag in ('node', 'way', 'relation')}
    for payload in data[1:]:
        extra = ET.fromstring(payload)
        if extra.tag != 'osm':
            raise ValueError('expected an OpenStreetMap API XML supplement')
        for e in extra:
            if e.tag not in ('node', 'way', 'relation'):
                continue
            key = (e.tag, e.get('id'))
            if key in known:
                if known[key].get('version') != e.get('version'):
                    raise ValueError(f'snapshot version mismatch for {key}: retake both inputs')
            else:
                known[key] = e
                root.append(e)
    nodes = {n.attrib['id']: (float(n.attrib['lon']), float(n.attrib['lat']))
             for n in root.findall('node')}
    ways = {}
    for e in root.findall('way'):
        refs = [n.attrib['ref'] for n in e.findall('nd')]
        if len(refs) >= 2 and all(k in nodes for k in refs):
            ways[e.attrib['id']] = [nodes[k] for k in refs]

    out, held = [], []
    for typ in ('node', 'way', 'relation'):
        for e in root.findall(typ):
            t = _tags(e)
            raw = t.get('natural')
            kind = {'node': {'tree': 'tree'}, 'way': {'tree_row': 'tree_row', 'wood': 'wood'},
                    'relation': {'wood': 'wood'}}[typ].get(raw)
            if kind is None:
                continue
            ident = f'osm/{typ}/{e.attrib["id"]}'
            try:
                if kind == 'wood' and t.get('leisure') in NON_WOOD_USES:
                    raise ValueError('conflicting sports/playground use')
                if typ == 'node':
                    geom = Point(*nodes[e.attrib['id']])
                elif typ == 'way':
                    pts = ways[e.attrib['id']]
                    if kind == 'wood' and pts[0] != pts[-1]:
                        raise ValueError('open woodland polygon')
                    geom = LineString(pts) if kind == 'tree_row' else Polygon(pts)
                elif t.get('type') == 'multipolygon':
                    geom = _wood_relation(e, ways)
                else:
                    raise ValueError('not a multipolygon relation')
                if geom.is_empty or not geom.is_valid:
                    raise ValueError('invalid geometry')
                out.append({
                    'type': 'Feature', 'geometry': mapping(geom),
                    'properties': {'id': ident, 'kind': kind,
                                   'source': {'provider': 'OpenStreetMap', 'id': ident, 'license': 'ODbL-1.0',
                                              'url': 'https://www.openstreetmap.org/' + ident[4:],
                                              'revision': e.get('version')},
                                   'tags': {k: t[k] for k in INTERESTING_TAGS if k in t}},
                })
            except (KeyError, ValueError) as exc:
                held.append({'id': ident, 'reason': str(exc)})
    return {
        'type': 'FeatureCollection',
        'properties': {'source_sha256': hashlib.sha256(data[0]).hexdigest(),
                       'supplement_sha256': [hashlib.sha256(v).hexdigest() for v in data[1:]],
                       'bounds_wgs84': root.find('bounds').attrib if root.find('bounds') is not None else None,
                       'attribution': {'text': ATTRIBUTION, 'url': OSM_COPYRIGHT, 'license': 'ODbL-1.0'},
                       'held': sorted(held, key=lambda d: d['id'])},
        'features': sorted(out, key=lambda f: f['properties']['id']),
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('snapshot', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--supplement', action='append', default=[], type=Path)
    a = p.parse_args()
    a.output.write_text(json.dumps(inventory(a.snapshot, a.supplement), ensure_ascii=False, indent=2) + '\n', encoding='utf8')


if __name__ == '__main__':
    main()
