#!/usr/bin/env python3
"""Rebuild a matched proof from an unmodified njupt-map checkout (Python 3.12)."""
import argparse
import functools
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import zlib

import numpy as np


def write_json(path, obj, **options):
    path.write_text(json.dumps(obj, ensure_ascii=False, **options) + '\n', encoding='utf-8')


def run_receipt(renderer, args, output):
    peak_rss_kib = None
    with output.open('wb') as stdout, output.with_suffix('.stderr').open('wb') as stderr:
        if sys.platform == 'linux':
            with subprocess.Popen([str(renderer), *args], stdout=stdout, stderr=stderr) as proc:
                _, status, usage = os.wait4(proc.pid, 0)
                proc.returncode = os.waitstatus_to_exitcode(status)
                peak_rss_kib = usage.ru_maxrss
            code = proc.returncode
        else:
            code = subprocess.run([str(renderer), *args], stdout=stdout, stderr=stderr).returncode
    if code:
        raise RuntimeError(f'renderer exited {code}; see {output.with_suffix(".stderr")}')
    return {'receipt': json.loads(output.read_text()), 'peak_rss_kib_linux': peak_rss_kib}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--map', required=True, type=Path)
    parser.add_argument('--out', required=True, type=Path)
    parser.add_argument('--renderer', type=Path)
    parser.add_argument('--camera', type=Path, default=Path('benchmarks/camera.json'))
    parser.add_argument('--time', default='2026-12-04T14:00:00+08:00')
    parser.add_argument('--bench', action='store_true')
    parser.add_argument('--reuse-pack', action='store_true', help='use the previously built identical geometry pair')
    args = parser.parse_args()
    source, out = args.map.resolve(), args.out.resolve()
    if out.is_relative_to(source):
        parser.error('--out must be outside the authored map checkout')
    if args.bench and not args.renderer:
        parser.error('--bench requires --renderer')
    active, baseline = out/'enabled', out/'disabled'
    sys.path.insert(0, str(source))
    from src.twin import __main__ as adapter
    compile_scene = adapter.compile_scene
    bake_inputs = {}

    # Pass the option to the exact author adapter without changing its checkout.
    def compile_with_bake(**kwargs):
        prepare = kwargs['terrain_builder']

        def capture(area, rules):
            terrain, waters = prepare(area, rules)
            bake_inputs['ground'] = terrain.ground
            return terrain, waters

        kwargs['terrain_builder'] = capture
        return compile_scene(**kwargs, baked_ground_light=True)

    if not args.reuse_pack:
        adapter.compile_scene = compile_with_bake
        sys.argv = [sys.argv[0], '--out', str(active)]
        adapter.main()
    data = json.loads((active/'manifest.json').read_bytes())
    desc = data.pop('baked_ground_light')
    baseline.mkdir(parents=True, exist_ok=True)
    (baseline/'manifest.json').write_text(json.dumps(data, ensure_ascii=False, indent=1), encoding='utf-8')
    pack = active/'twin.pack'
    # Use a hard link on first capture; catch stale outputs rather than
    # accidentally compare geometry from different source revisions.
    if not (baseline/'twin.pack').is_file():
        os.link(pack, baseline/'twin.pack')
    with pack.open('rb') as f:
        digest = hashlib.file_digest(f, 'sha256').hexdigest()
    with (baseline/'twin.pack').open('rb') as f:
        if hashlib.file_digest(f, 'sha256').hexdigest() != digest:
            raise ValueError('previous baseline/twin.pack differs; use an empty evidence directory')
    metadata = {'baked_ground_light': desc}
    compact = json.dumps(metadata, separators=(',', ':')).encode()
    w, h = desc['size']
    texels = np.frombuffer(bytes.fromhex(desc['rg8_hex']), dtype='u1').reshape(h, w, 2)
    lo, hi = desc['grade_m']
    grid = {'size': [w,h], 'texture_bytes': texels.nbytes, 'compact_json_field_bytes': len(compact),
            'uncompressed_manifest_body_delta_bytes':
                (active/'manifest.json').stat().st_size - (baseline/'manifest.json').stat().st_size,
            'deflated_json_field_bytes': len(zlib.compress(compact)), 'local_bounds_m': desc['bounds_m'],
            'max_grade_rounding_m': (hi-lo)/510.,
            'non_neutral_sky_texels': int(np.count_nonzero(texels[...,0] != 255))}
    if bake_inputs:
        west, south, east, north = desc['bounds_m']
        grade = np.array([[bake_inputs['ground'](west + (x+.5)*(east-west)/w, south + (y+.5)*(north-south)/h)
                           for x in range(w)] for y in range(h)])
        delta = np.abs((lo + texels[...,1]*(hi-lo)/255.) - grade)
        grid['vs_authored_grade_mae_m'] = float(delta.mean())
        grid['vs_authored_grade_max_m'] = float(delta.max())
    report = {'map_revision': subprocess.check_output(['git','-C',str(source),'rev-parse','HEAD'],text=True).strip(),
              'pack_sha256_both': digest, 'pack_bytes_both': pack.stat().st_size, 'ground_texture': grid}
    if args.renderer:
        camera = args.camera.resolve()
        renderer = args.renderer.resolve()
        report['camera_sha256'] = hashlib.sha256(camera.read_bytes()).hexdigest()
        report['capture_time'] = args.time
        capture = {}
        for side, folder in [('disabled', baseline), ('enabled', active)]:
            common = ['--data',str(folder),'--time',args.time]
            capture[side] = run_receipt(renderer, [*common, '--camera',str(camera),
                '--out',str(out/f'{side}.png')], out/f'{side}.json')
            if args.bench:
                capture[side]['benchmark'] = run_receipt(renderer, [
                    *common,'--bench','--width','480','--height','270'], out/f'{side}-bench.json')
        from PIL import Image
        a, b = (np.asarray(Image.open(out/f'{side}.png').convert('RGB'), dtype=np.int16)
                for side in ('disabled','enabled'))
        if a.shape != b.shape:
            raise ValueError('matched render dimensions changed')
        diff = np.abs(a-b)
        report['pixels'] = {'dimensions': [a.shape[1],a.shape[0]],
                            'changed_fraction': float(np.any(diff != 0, axis=-1).mean()),
                            'mean_rgb_abs_code_delta': float(diff.mean()),
                            'max_rgb_abs_code_delta': int(diff.max())}
        report['render'] = capture
    write_json(out/'proof.json', report, indent=2)


if __name__ == '__main__':
    main()
