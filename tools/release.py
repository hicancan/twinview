"""Build and verify the Web, Android and Windows release assets at one source commit."""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parents[1]
VARIANTS = ('webgpu-only', 'dual')
ABIS = {'arm64-v8a': 183, 'x86_64': 62}
WASM_MAGIC = b'\0asm\1\0\0\0'
DLL = 'twinview_native.dll'
HEADER = 'include/twinview_native.h'


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def command(*args, cwd=ROOT):
    return subprocess.run(list(map(str, args)), cwd=cwd, check=True, stdout=subprocess.PIPE,
                          encoding='utf-8').stdout.strip()


def version():
    values = [json.loads((ROOT/'web/package.json').read_text('utf-8'))['version']]
    for path in ('Cargo.toml', 'windows/Cargo.toml', 'android/host/Cargo.toml'):
        with (ROOT/path).open('rb') as file:
            values.append(tomllib.load(file)['package']['version'])
    require(len(set(values)) == 1 and bool(re.fullmatch(r'\d+\.\d+\.\d+', values[0])), f'versions differ: {values}')
    return values[0]


def revision():
    sha = command('git', 'rev-parse', 'HEAD^{commit}')
    require(re.fullmatch('[0-9a-f]{40}', sha), f'expected a full source revision: {sha}')
    return sha


def write_zip(path, files):
    with zipfile.ZipFile(path, 'w') as z:
        for name, data in sorted(files.items()):
            entry = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            entry.create_system = 3
            entry.external_attr = 0o100644 << 16
            z.writestr(entry, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)


def common():
    return {'LICENSE': (ROOT/'LICENSE').read_bytes(), 'REVISION': (revision()+'\n').encode()}


def binary_name(v, variant):
    return f'twinview-{variant}-{v}.wasm'


def platform_zip(v, platform):
    return f'twinview-{platform}-{v}.zip'


def web(src, out, v):
    package = json.loads((src/'package.json').read_text('utf-8'))
    require((package['name'], package['version']) == ('twinview', v), 'Web package name/version mismatch')
    for name, data in common().items():
        (src/name).write_bytes(data)
    # Pack the library output, never the repository, preview, or scene data.
    for path in src.rglob('*'):
        if path.is_file():
            require(path.name in (*common_names, 'package.json') or path.suffix in ('.js', '.mjs', '.ts', '.wasm'),
                    f'unexpected library file: {path.relative_to(src)}')
    npm = shutil.which('npm.cmd') or shutil.which('npm')
    command(npm, 'pack', '--ignore-scripts', '--pack-destination', out, cwd=src)
    for variant in VARIANTS:
        shutil.copyfile(src/'pkg'/variant/'twinview_bg.wasm', out/binary_name(v, variant))
    check_web(out, v)
    # Install the actual tarball, offline, from a clean consumer directory.
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        (d/'package.json').write_text('{"private":true,"type":"module"}\n', 'utf-8')
        command(npm, 'install', '--offline', '--ignore-scripts', '--no-package-lock', '--no-audit',
                '--no-fund', out/f'twinview-{v}.tgz', cwd=d)
        shutil.copyfile(ROOT/'tools/smoke-release-web.mjs', d/'smoke.mjs')
        print(command('node', 'smoke.mjs', cwd=d))


common_names = ('LICENSE', 'REVISION')


def check_web(out, v):
    with tarfile.open(out/f'twinview-{v}.tgz', 'r:gz') as bundle:
        def get(path):
            return bundle.extractfile(f'package/{path}').read()
        require(get('REVISION').decode().strip() == revision(), 'web revision mismatch')
        require(get('pkg/mode.js').strip() == b"export default 'auto';", 'expected small-first WebGPU with fallback')
        for variant in VARIANTS:
            data = get(f'pkg/{variant}/twinview_bg.wasm')
            require(data.startswith(WASM_MAGIC) and data == (out/binary_name(v, variant)).read_bytes(),
                    f'{variant}: missing, invalid, or mismatched standalone wasm')
            require(get(f'pkg/{variant}/twinview.js'), f'{variant}: wasm glue missing')


def windows(src, out, v):
    files = common()
    lib = src/DLL
    h = ROOT/'windows'/HEADER
    image = lib.read_bytes()
    offset, = struct.unpack_from('<I', image, 60)
    require(image[:2] == b'MZ' and image[offset:offset+6] == b'PE\x00\x00\x64\x86', 'expected x64 PE DLL')
    symbols = set(re.findall(r'\b(twinview_native_\w+)\s*\(', h.read_text('utf-8')))
    require('twinview_native_abi_version' in symbols, 'ABI query missing from C header')
    handle = ctypes.CDLL(str(lib))  # Proves the shipped DLL and its runtime dependencies load on x64 Windows.
    for symbol in symbols:
        getattr(handle, symbol)
    require(handle.twinview_native_abi_version() == 1, 'unsupported Windows C ABI')
    implib = next((p for p in (src/(DLL+'.lib'), src/'twinview_native.lib') if p.is_file()), None)
    require(implib is not None, 'Windows C import library missing')
    files.update({DLL: image, HEADER: h.read_bytes(), 'twinview_native.lib': implib.read_bytes()})
    write_zip(out/platform_zip(v, 'windows-x64'), files)
    print(f'Loaded AMD64 DLL; {len(symbols)} header exports resolved; ABI 1.')


def android(src, out, v):
    files = common()
    for abi, machine in ABIS.items():
        rel = f'jniLibs/{abi}/libtwinview_native.so'
        b = (src/rel).read_bytes()
        require(b[:6] == b'\x7fELF\x02\x01' and struct.unpack_from('<H', b, 18)[0] == machine,
                f'{rel}: ELF class, endianness or machine mismatch')
        files[rel] = b
    kt = list((src/'kotlin').rglob('*.kt'))
    require(len(kt) == 2 and any(p.name == 'TwinSurfaceHandle.kt' for p in kt), 'generated Kotlin or bridge missing')
    for path in kt:
        files[path.relative_to(src).as_posix()] = path.read_bytes()
    write_zip(out/platform_zip(v, 'android'), files)
    print(f'Packaged {len(ABIS)} verified SurfaceView libraries with Kotlin bindings.')


def verify(out, v):
    expected = {f'twinview-{v}.tgz', *(binary_name(v, a) for a in VARIANTS),
                *(platform_zip(v, p) for p in ('windows-x64', 'android'))}
    # Allow updating the two derived manifests when verifying an already assembled directory.
    require({p.name for p in out.iterdir() if p.name not in ('SHA256SUMS', 'release.json')} == expected,
            'release matrix incomplete or contains unexpected assets')
    check_web(out, v)
    for platform in ('windows-x64', 'android'):
        with zipfile.ZipFile(out/platform_zip(v, platform)) as z:
            require(z.testzip() is None and z.read('REVISION').decode().strip() == revision(),
                    f'{platform}: CRC or source revision mismatch')
            required = {DLL, HEADER, 'twinview_native.lib'} if platform=='windows-x64' else {
                *(f'jniLibs/{abi}/libtwinview_native.so' for abi in ABIS), 'kotlin/twinview/TwinSurfaceHandle.kt'}
            require(required <= set(z.namelist()), f'{platform}: incomplete distribution')
    def digest(name):
        return hashlib.sha256((out/name).read_bytes()).hexdigest()
    manifest = {'version':v,'revision':revision(),'assets':{
        name:{'bytes':(out/name).stat().st_size,'sha256':digest(name)} for name in sorted(expected)}}
    (out/'release.json').write_bytes((json.dumps(manifest, indent=2)+'\n').encode())
    (out/'SHA256SUMS').write_bytes(''.join(f'{digest(n)}  {n}\n' for n in sorted(expected|{'release.json'})).encode())
    print(json.dumps(manifest, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('job', choices=['version', 'web', 'windows', 'android', 'verify'])
    parser.add_argument('--source', type=Path)
    parser.add_argument('--out', type=Path, default=Path('dist'))
    parser.add_argument('--tag')
    args = parser.parse_args()
    v = version()
    if args.tag:
        require(args.tag == f'v{v}', f'{args.tag} does not match v{v}')
    if args.job == 'version':
        print(v); return
    out = args.out.resolve(); out.mkdir(parents=True, exist_ok=True)
    if args.job == 'verify':
        verify(out, v); return
    if not args.source:
        parser.error(f'{args.job} requires --source')
    {'windows':windows, 'android':android, 'web':web}[args.job](args.source.resolve(), out, v)


if __name__ == '__main__':
    main()
