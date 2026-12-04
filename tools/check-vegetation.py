#!/usr/bin/env python3
"""Compare real twin packs and verify attributed tree anchors against packed foliage."""
from __future__ import annotations

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
from struct import pack as encode_count

from twinview_compile.pack import load_pack, read_packed_section


def digest(data):
    return sha256(data).hexdigest()


def pack(path):
    manifest, raw = load_pack(path)
    p_count = manifest['palette']['count']
    palette = read_packed_section(raw, manifest['palette'])[0]
    leaf_ids = {i for i, m in enumerate(manifest['materials']) if m['pattern']['kind'] == 'foliage'}
    rows = Counter()
    for chunk in manifest['chunks']:
        part = read_packed_section(raw, chunk)
        for row in part[3]:
            ref = row[7]
            shared = ref < p_count
            mesh = palette[ref] if shared else part[0][ref-p_count]
            if mesh[5] in leaf_ids:
                rows[(round(row[0],5), round(row[1],5), shared)] += 1
    eager = manifest['eager']
    meshes, vertices, indices, instances = read_packed_section(raw, eager)
    # Eager chunk local meshes start at the public palette count. Normalize
    # indices before comparing; an extra streamed palette entry must not
    # look like a change to coarse geometry or instance transforms.
    normalized = sha256()
    for material in manifest['materials']:
        normalized.update(json.dumps(material, sort_keys=True).encode('utf8'))
    normalized.update(repr(meshes).encode('utf8'))
    normalized.update(encode_count('<QQ', vertices.nbytes, indices.nbytes))
    normalized.update(vertices.tobytes())
    normalized.update(indices.tobytes())
    normalized.update(repr([(*r[:7], r[7]-p_count, *r[8:]) for r in instances]).encode('utf8'))
    return {
        'pack_bytes': len(raw), 'pack_sha256': digest(raw),
        'manifest_bytes': (path / 'manifest.json').stat().st_size,
        'decoded_bytes': sum(r['raw_length'] for r in (eager, manifest['palette'], *manifest['chunks'])),
        'eager_sha256': digest(raw[:eager['length']]), 'eager_bytes': eager['length'],
        'eager_geometry_sha256': normalized.hexdigest(),
        'palette_bytes': manifest['palette']['length'],
        'foliage_entries': sum(rows.values()),
        'palette_foliage_entries': sum(count for (x,y,shared),count in rows.items() if shared),
    }, rows


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--before', type=Path, required=True)
    p.add_argument('--after', type=Path, required=True)
    p.add_argument('--world-report', type=Path, required=True)
    p.add_argument('--receipt', type=Path, required=True)
    a = p.parse_args()
    before, old_packed = pack(a.before)
    after, packed = pack(a.after)
    evidence = json.loads(a.world_report.read_text(encoding='utf8'))['vegetation']
    source_rows = evidence['placements']
    missed = [row for row in source_rows if packed[(*row['local_xy_m'],True)] == 0]
    mismatched = [row for row in source_rows if row['source_geometry_distance_m'] > .001]
    old_xy = {(x,y) for x,y,_ in old_packed}
    new_xy = {(x,y) for x,y,_ in packed}
    lost = old_xy - new_xy
    wood_only = all(row['rule'] == 'derived_wood' for row in source_rows)
    receipt = {
        'legacy_foliage_anchor_count': len(old_xy),
        'legacy_foliage_anchors_retained': len(old_xy) - len(lost),
        'before': before, 'after': after, 'eager_unchanged': before['eager_geometry_sha256'] == after['eager_geometry_sha256'],
        'attributed_anchor_count': len(source_rows),
        'packed_attributed_palette_anchors': len(source_rows) - len(missed),
        'missing_attributed_palette_anchors': len(missed),
        'by_evidence_kind': dict(Counter(row['rule'] for row in source_rows)),
        'by_source': dict(Counter(row['source']['id'] for row in source_rows)),
        'max_anchor_to_source_geometry_m': max((r['source_geometry_distance_m'] for r in source_rows), default=None),
        'delta_wire_bytes': after['pack_bytes'] + after['manifest_bytes'] - before['pack_bytes'] - before['manifest_bytes'],
        'delta_decoded_bytes': after['decoded_bytes'] - before['decoded_bytes'],
        'note': 'Distances test containment/alignment to mapped geometry, not actual trunk positions or field accuracy.',
    }
    a.receipt.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    if missed or mismatched or not receipt['eager_unchanged'] or (wood_only and lost):
        raise SystemExit('vegetation pack evidence check failed')


if __name__ == '__main__':
    main()
