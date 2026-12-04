"""Audit streamed payload envelopes against independently decoded NJTS geometry."""
from __future__ import annotations
import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path

import numpy as np

from .pack import load_pack, read_packed_section


def audit(path, reference=None):
    manifest, blob = load_pack(path)
    palette = read_packed_section(blob, manifest['palette'])
    categories = Counter()
    exceedance = 0.
    beyond_owners = 0
    samples = 0
    for chunk in manifest['chunks']:
        section = read_packed_section(blob, chunk)
        lo, hi = np.asarray(chunk['bounds_m'], dtype=np.float64).reshape(2, 3)
        owner_lo, owner_hi = np.asarray(chunk['bounds'], dtype=np.float64).reshape(2, 2)
        outside = False
        categories.update(chunk['content'])
        for instance in section[3]:
            xyz, (qx, qy, qz, qw, mesh_id) = instance[:3], instance[3:8]
            if qx or qy:
                raise ValueError('compiler unexpectedly wrote a non-vertical instance')
            source, idx = (palette, mesh_id) if mesh_id < len(palette[0]) else (section, mesh_id-len(palette[0]))
            first, size, _, _, scale, material, flags = source[0][idx]
            if not size:
                continue
            q = np.array([qz, qw], dtype=np.float32)
            q /= np.linalg.norm(q)
            qz, qw = q
            cs, sn = 1 - 2*qz*qz, 2*qz*qw
            matrix = np.array(((cs, sn, 0), (-sn, cs, 0), (0, 0, 1)), dtype=np.float32)
            coords = source[1]['p'][first:first+size].astype(np.float32)*scale
            position = np.asarray(xyz, dtype=np.float32)
            world = coords @ matrix + position
            samples += len(world)
            cloud_lo, cloud_hi = world.min(axis=0), world.max(axis=0)
            if flags & 1 and manifest['materials'][material]['pattern'].get('kind')=='foliage':
                base, top = coords.min(axis=0), coords.max(axis=0)
                half = (top-base)*.5
                if min(half) >= .15:
                    center = (base+top)*.5 @ matrix + position
                    reach = np.array([1.125*np.hypot(*half[:2])]*2 + [half[2]])
                    cloud_lo, cloud_hi = np.minimum(cloud_lo,center-reach), np.maximum(cloud_hi,center+reach)
            exceedance = max(exceedance, np.max(lo-cloud_lo), np.max(cloud_hi-hi))
            outside |= bool(np.any(cloud_lo[:2]<owner_lo) or np.any(cloud_hi[:2]>owner_hi))
        beyond_owners += outside
    result = dict(chunks=len(manifest['chunks']), content=dict(categories),
                  checked_instance_vertices=samples, inaccurate_owner_cells=beyond_owners,
                  max_outside_payload_bounds_m=float(exceedance),
                  pack_bytes=len(blob), pack_sha256=sha256(blob).hexdigest(),
                  manifest_bytes=(path/'manifest.json').stat().st_size,
                  chunks_with_whole_tile_error=sum('geometric_error_m' in c for c in manifest['chunks']),
                  chunks_with_canonical_building_error=sum('canonical_building_error_m' in c for c in manifest['chunks']))
    if reference:
        _, original = load_pack(reference)
        result['baseline_pack_bytes'] = len(original)
        result['baseline_manifest_bytes'] = (reference/'manifest.json').stat().st_size
        result['wire_geometry_identical_to_baseline'] = blob == original
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('bundle', type=Path)
    p.add_argument('--baseline', type=Path)
    args = p.parse_args()
    result = audit(args.bundle,args.baseline)
    print(json.dumps(result,indent=2,sort_keys=True))
    if result['max_outside_payload_bounds_m']>0 or result.get('wire_geometry_identical_to_baseline') is False:
        raise SystemExit(1)


if __name__ == '__main__':
    main()
