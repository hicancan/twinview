"""Write and read a twin pack of independently compressed single ranges."""
from __future__ import annotations
from dataclasses import dataclass, field
import json
import math
import struct
import zlib

import numpy as np

from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from .mesh import Part

FORMAT = 'njupt-twin/2'
PACK_NAME = 'twin.pack'
MAGIC = b'NJTS'
HEADER_SIZE = 32
MAX_SECTION_SIZE = 32 * 1024 * 1024
UV_UNIT = 64          # pattern coordinates are stored in 1/64 metre
NONE = 0xFFFF
COARSE = 1
PHYSICAL_SUPPORT_ONLY = 0x0004  # eager physical instance, never a draw, pick or shadow source
PALETTE = 1


@dataclass
class Mesh:
    material: int
    positions: np.ndarray       # local metres
    normals: np.ndarray
    uvs: np.ndarray
    ao: np.ndarray
    palette: bool = False
    position_step_m: float | None = None  # shared lattice for physically joined meshes


@dataclass
class Instance:
    mesh: int                   # global id: palette ids first, then the section's own after P
    x: float
    y: float
    z: float
    yaw: float = 0.
    building: int = NONE
    room: int = NONE
    flags: int = 0


@dataclass
class Section:
    meshes: list = field(default_factory=list)
    instances: list = field(default_factory=list)


def mesh_from(part: Part, material: int, origin=(0., 0., 0.), palette=False, receiver=None) -> Mesh:
    p, n, uv, ao = part.arrays()
    if not palette and len(p):
        if receiver == 'building':
            # Down-facing band/eave soffits receive mostly ground bounce (no direct sky).
            ao = np.minimum(ao, 1. - .36 * np.maximum(0., -n[:, 2]))
        elif receiver == 'window':
            # Local +Y is outward. Recessed jambs and panes near the back of the
            # surround see less sky than the proud front frame. Preserve authored AO.
            depth = p[:, 1].max()
            if depth > 1.e-6:
                ao = np.minimum(ao, .72 + .28 * np.clip(p[:, 1] / depth, 0., 1.))
    return Mesh(material, p - np.asarray(origin), n, uv, ao, palette)


def mesh_scale(positions, position_step_m=None):
    extent = float(np.abs(positions).max()) if len(positions) else 0.
    scale = max(extent / 32000., 1e-4) if position_step_m is None else float(position_step_m)
    if not math.isfinite(scale) or scale <= 0 or extent / scale > 32767:
        raise ValueError('mesh positions do not fit their declared quantization lattice')
    return scale


def payload_bounds(section, palette, materials):
    """Conservative world extent of the actual NJTS vertices + crown proxies."""
    # Work once per mesh, not once per reused tree / facade element. Rounding
    # the component-wise extrema is exact before the instance's rotation.
    def local_bounds(mesh):
        if not len(mesh.positions):
            return None
        scale = mesh_scale(mesh.positions, mesh.position_step_m)
        bound = np.stack((mesh.positions.min(axis=0), mesh.positions.max(axis=0)))
        lo, hi = np.round(bound / scale) * np.float32(scale)
        foliage = mesh.palette and materials[mesh.material]['pattern'].get('kind') == 'foliage'
        return (lo + hi) * .5, (hi - lo) * .5, foliage

    local = list(map(local_bounds, (*palette.meshes, *section.meshes)))
    bounds = {}
    for inst in section.instances:
        if inst.flags & PHYSICAL_SUPPORT_ONLY:
            continue
        value = local[inst.mesh]
        if value is None:
            continue
        centre, half, foliage = value
        qz, qw = [round(32767 * f(inst.yaw / 2)) for f in (math.sin, math.cos)]
        norm = qz*qz + qw*qw
        c, s = (qw*qw - qz*qz)/norm, 2*qz*qw/norm
        tx, ty, tz = np.asarray((inst.x, inst.y, inst.z), dtype=np.float32)
        at = np.array((tx + c*centre[0] - s*centre[1],
                       ty + s*centre[0] + c*centre[1], tz + centre[2]))
        extent = np.array((abs(c)*half[0] + abs(s)*half[1],
                           abs(s)*half[0] + abs(c)*half[1], half[2]))
        if foliage:
            extent[:2] = np.maximum(extent[:2], 1.125*np.hypot(half[0], half[1]))
        low, high = at - extent, at + extent
        # Include the instance's Z plane for presentation flattening and pad
        # outward for float32 transforms after serialization on the client.
        low[2], high[2] = min(low[2], tz), max(high[2], tz)
        if inst.building in bounds:
            prev = bounds[inst.building]
            low, high = np.minimum(prev[0], low), np.maximum(prev[1], high)
        bounds[inst.building] = low, high
    return {key: rounded_bounds(lo, hi) for key, (lo, hi) in bounds.items()}


def rounded_bounds(lower, upper):
    pad = .002 + np.maximum(abs(lower), abs(upper)) * 1e-6
    return np.array((np.floor((lower-pad)*1000)/1000, np.ceil((upper+pad)*1000)/1000))


def symmetric_envelope_bound(a, b):
    """Both nonempty surfaces lie in the union AABB.

    The distance from any point on one surface to any point on the other
    therefore cannot exceed the AABB's diameter. This is an upper bound to
    the bidirectional Hausdorff error, not a point estimate of that error.
    """
    low, high = np.minimum(a[0],b[0]), np.maximum(a[1],b[1])
    return math.ceil(math.dist(low,high)*1000)/1000


def encode(section: Section) -> bytes:
    """One section. Mesh ids in instances are global: the palette section holds 0..P-1, every other section its own
    meshes from P on."""
    tables, vertices, indices = [], [], []
    first_vertex = first_index = 0
    for mesh in section.meshes:
        count = len(mesh.positions)
        scale = mesh_scale(mesh.positions, mesh.position_step_m)
        q = np.round(mesh.positions / scale).astype('<i2')
        nrm = np.round(mesh.normals * 127).astype('i1')
        # pattern coordinates relative to the mesh's own lowest corner, so they stay in range
        uv = mesh.uvs - (mesh.uvs.min(axis=0) if count else 0)
        uv = np.clip(np.round(uv * UV_UNIT), -32768, 32767).astype('<i2')
        ao = np.clip(np.round(mesh.ao * 255), 0, 255).astype('u1')
        v = np.zeros(count, dtype=[('p', '<i2', 3), ('n', 'i1', 3), ('ao', 'u1'), ('uv', '<i2', 2), ('r', '<u2')])
        v['p'], v['n'], v['ao'], v['uv'] = q, nrm, ao, uv
        # Weld complete *encoded* vertices, not positions: UV seams, hard normals and AO survive.
        # Number by first use (triangle order); indices remain relative to this mesh's first vertex.
        _, first, inverse = np.unique(v.view('V16'), return_index=True, return_inverse=True)
        order = first.argsort()
        vertices.append(v[first[order]].tobytes())
        indices.append(order.argsort()[inverse].astype('<u4').tobytes())
        tables.append(struct.pack('<IIIIfHH', first_vertex, len(first), first_index, count, scale, mesh.material,
                                  PALETTE if mesh.palette else 0))
        first_vertex += len(first); first_index += count
    inst = []
    for i in section.instances:
        half = i.yaw / 2
        q = [0., 0., math.sin(half), math.cos(half)]
        inst.append(struct.pack('<fff4hHHHHI', i.x, i.y, i.z, *[int(round(c * 32767)) for c in q],
                                i.mesh, i.building, i.room, i.flags, 0))
    header = MAGIC + struct.pack('<IIII3I', len(section.meshes), len(section.instances), first_vertex, first_index, 0, 0, 0)
    return header + b''.join(tables) + b''.join(vertices) + b''.join(indices) + b''.join(inst)


def _validate_ground_support(manifest, palette, eager, chunks):
    """Fail closed before any malformed physical geometry reaches a pack."""
    decl = manifest.get('ground_support')
    if 'ground_support' in manifest and decl != {'format':'heightfield-walk/1'}:
        raise ValueError('unsupported ground_support declaration')
    if any(i.flags & PHYSICAL_SUPPORT_ONLY for sec in [palette,*(row[3] for row in chunks)]
           for i in sec.instances):
        raise ValueError('physical support belongs to eager only')
    seen=set()
    for inst in eager.instances:
        if not (inst.flags & PHYSICAL_SUPPORT_ONLY):
            continue
        k=inst.mesh-len(palette.meshes)
        if (not decl or inst.flags != PHYSICAL_SUPPORT_ONLY or inst.yaw != 0
                or not all(math.isfinite(v) for v in (inst.x,inst.y,inst.z))
                or inst.room != NONE or inst.building != NONE
                or not 0<=k<len(eager.meshes) or inst.mesh>0xffff):
            raise ValueError('physical support requires an anonymous identity eager-local instance')
        mesh=eager.meshes[k]
        if mesh.palette or not 0<=mesh.material<len(manifest['materials']):
            raise ValueError('physical support must be local and use a valid neutral material index')
        if k in seen:
            raise ValueError('repeated physical ground support mesh')
        seen.add(k)
        xyz=np.asarray(mesh.positions)
        if xyz.ndim != 2 or xyz.shape[1] != 3 or not len(xyz) or len(xyz)%3 or not np.isfinite(xyz).all():
            raise ValueError('physical support requires finite triangles')
        # Test the bytes a consumer gets, not doubles that will turn into
        # a flipped or collapsed triangle during signed-int16 quantization.
        scale=mesh_scale(xyz,mesh.position_step_m)
        xy=np.rint(xyz[:,:2]/scale).astype(np.int64).reshape(-1,3,2)
        e=xy[:,1]-xy[:,0]; f=xy[:,2]-xy[:,0]
        if np.any(e[:,0]*f[:,1]-e[:,1]*f[:,0]<=0):
            raise ValueError('physical support requires upward, nondegenerate packed triangles')
    if any(i.mesh-len(palette.meshes) in seen for i in eager.instances if not i.flags & PHYSICAL_SUPPORT_ONLY):
        raise ValueError('a support mesh cannot also be visual geometry')
    if decl and not seen:
        raise ValueError('declared physical support requires eager faces')


def write(out_dir, manifest: dict, palette: Section, eager: Section, chunks: list):
    """Eager coverage, palette, then independently streamable multi-content chunks."""
    _validate_ground_support(manifest, palette, eager, chunks)
    out_dir.mkdir(parents=True, exist_ok=True)
    blob = bytearray()

    def append(section):
        raw = encode(section)
        if len(raw) > MAX_SECTION_SIZE:
            raise ValueError('NJTS section exceeds decoded size limit')
        wire = zlib.compress(raw, level=9, wbits=-zlib.MAX_WBITS)
        if len(wire) > MAX_SECTION_SIZE:
            raise ValueError('DEFLATE section exceeds compressed size limit')
        result = {'offset': len(blob), 'length': len(wire), 'raw_length': len(raw)}
        blob.extend(wire)
        return result

    manifest['format'], manifest['pack'] = FORMAT, PACK_NAME
    manifest['eager'] = append(eager)
    manifest['palette'] = {**append(palette), 'count': len(palette.meshes)}
    manifest['chunks'] = []
    # Envelopes computed from the coarse representation, not ownership cells
    # nor source bounding boxes. Ignore noncanonical eager land/water geometry.
    coarse = Section(eager.meshes, [i for i in eager.instances if i.flags & COARSE])
    reference = payload_bounds(coarse,palette,manifest['materials'])
    for cid, bounds, buildings, section, content in chunks:
        desc = {'id': cid, 'bounds': [round(b, 2) for b in bounds], **append(section),
                'buildings': buildings, 'content': sorted(content)}
        envelopes = payload_bounds(section,palette,manifest['materials'])
        if envelopes:
            regions = np.array(list(envelopes.values()))
            desc['bounds_m'] = [*regions[:,0].min(axis=0), *regions[:,1].max(axis=0)]
            matched = set(buildings).intersection(reference,envelopes)
            # Evidence explicitly names matched canonical IDs so a mixed chunk
            # doesn't claim its terrain, vegetation, context or props have a fallback.
            if matched:
                errors = {str(b):symmetric_envelope_bound(reference[b],envelopes[b]) for b in sorted(matched)}
                desc['canonical_building_error_m'] = errors
                if matched == set(envelopes) and NONE not in matched:
                    desc['geometric_error_m'] = max(errors.values())
        manifest['chunks'].append(desc)
    (out_dir / PACK_NAME).write_bytes(blob)
    (out_dir / 'manifest.json').write_text(json.dumps(manifest, ensure_ascii=False, indent=1),
                                           encoding='utf-8', newline='\n')
    return len(blob)


def _wire_range(descriptor):
    try:
        offset, length, raw_length = (descriptor[k] for k in ('offset', 'length', 'raw_length'))
    except (KeyError, TypeError) as exc:
        raise ValueError('section requires offset, length and raw_length') from exc
    if (any(type(v) is not int for v in (offset, length, raw_length))
            or offset < 0 or not 2 <= length <= MAX_SECTION_SIZE
            or not HEADER_SIZE <= raw_length <= MAX_SECTION_SIZE):
        raise ValueError('invalid section offset, length or raw_length')
    return offset, length, raw_length


def validate_pack(manifest, size):
    """Check the wire layout without inflating any sections."""
    if not isinstance(manifest, dict) or manifest.get('format') != FORMAT:
        raise ValueError(f'expected twin pack format {FORMAT}')
    if manifest.get('pack') != PACK_NAME:
        raise ValueError(f'expected pack file {PACK_NAME}')
    if not isinstance(manifest.get('chunks'), list):
        raise ValueError('pack chunks must be a list')
    try:
        sections = (manifest['eager'], manifest['palette'], *manifest['chunks'])
    except KeyError as exc:
        raise ValueError('pack requires eager and palette') from exc
    end = 0
    for descriptor in sections:
        offset, length, _ = _wire_range(descriptor)
        if offset != end:
            raise ValueError('pack section ranges must be contiguous and in order')
        end += length
    if end != size:
        raise ValueError('pack size does not match section ranges')


def load_pack(directory):
    manifest = json.loads((directory / 'manifest.json').read_bytes())
    blob = (directory / PACK_NAME).read_bytes()
    validate_pack(manifest, len(blob))
    return manifest, blob


def decode_section(wire, raw_length):
    """Inflate exactly one complete raw DEFLATE stream without parsing its NJTS result."""
    if not 2 <= len(wire) <= MAX_SECTION_SIZE:
        raise ValueError('invalid compressed section length')
    if type(raw_length) is not int or not HEADER_SIZE <= raw_length <= MAX_SECTION_SIZE:
        raise ValueError('invalid section raw_length')
    decoder = zlib.decompressobj(wbits=-zlib.MAX_WBITS)
    try:
        raw = decoder.decompress(wire, raw_length + 1)
    except zlib.error as exc:
        raise ValueError('invalid raw DEFLATE section') from exc
    if len(raw) > raw_length or decoder.unconsumed_tail:
        raise ValueError('DEFLATE section exceeds raw_length')
    if not decoder.eof:
        raise ValueError('truncated DEFLATE section')
    if decoder.unused_data:
        raise ValueError('trailing bytes after DEFLATE section')
    if len(raw) != raw_length:
        raise ValueError('DEFLATE section does not match raw_length')
    return raw


def read_packed_section(blob, descriptor):
    offset, length, raw_length = _wire_range(descriptor)
    if offset + length > len(blob):
        raise ValueError('section range extends beyond the pack')
    return read_section(decode_section(memoryview(blob)[offset:offset + length], raw_length))


def resolve(palette, count: int, section, ref: int):
    """Where a global mesh id used in `section` lives: (that section's data, its local index)."""
    return (palette, ref) if ref < count else (section, ref - count)


def read_section(data: bytes):
    """The inverse of encode, for checks and previews."""
    if len(data) < HEADER_SIZE or data[:4] != MAGIC:
        raise ValueError('not an NJTS section')
    meshes_n, inst_n, vert_n, idx_n = struct.unpack_from('<IIII', data, 4)
    size = HEADER_SIZE + 24 * meshes_n + 16 * vert_n + 4 * idx_n + 32 * inst_n
    if size != len(data):
        raise ValueError(f'NJTS tables require {size} bytes, got {len(data)}')
    off = HEADER_SIZE
    meshes = [struct.unpack_from('<IIIIfHH', data, off + 24 * k) for k in range(meshes_n)]
    off += 24 * meshes_n
    dt = np.dtype([('p', '<i2', 3), ('n', 'i1', 3), ('ao', 'u1'), ('uv', '<i2', 2), ('r', '<u2')])
    verts = np.frombuffer(data, dtype=dt, count=vert_n, offset=off); off += 16 * vert_n
    idx = np.frombuffer(data, dtype='<u4', count=idx_n, offset=off); off += 4 * idx_n
    inst = [struct.unpack_from('<fff4hHHHHI', data, off + 32 * k) for k in range(inst_n)]
    return meshes, verts, idx, inst
