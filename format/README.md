# Twin pack v2

The format ID `njupt-twin/2` and filenames `manifest.json` and `twin.pack`
are wire identifiers retained for compatibility. A compiled bundle is
self-contained: the renderer does not resolve author layers, imagery or
provider references.

## Manifest

- `crs` and `origin_easting_northing` define the projected metre frame. Subtract
  that origin to get local X/Y; X is east and Y is north. `origin_lonlat` is the
  WGS84 longitude/latitude of the same origin.
- Z is local elevation in metres. With authored relief, optional
  `vertical_datum` declares the zero's reference system and height plus any
  dataset attribution. Mesh, label, building-base and camera heights use that
  shared ordinate. A building's local storey zero is its common base, not the
  world Z zero.
- `buildings` and `rooms` contain ordered canonical IDs. `materials` contains
  ordered IDs, sRGB base colors, metallic/roughness, procedural pattern
  parameters, and optional room emission. It does not embed textures.
- Optional `place_anchors` entries identify authored indoor places by `id` and
  `floor`, with `position_m:[x,y,z]` and optional `floor_sector`. They are not
  physical threshold or routing guarantees.
- `eager`, `palette` and `chunks[]` describe independent sections. Palette
  gives its mesh `count`; each chunk adds `id`, `bounds:[xmin,ymin,xmax,ymax]`
  in local metres and the canonical `buildings` indices it replaces.
  `bounds` is the ownership cell, not necessarily the payload envelope.
  New packs give a conservative `bounds_m:[xmin,ymin,zmin,xmax,ymax,zmax]`
  in the same local frame, including decoded instances across cell boundaries
  and camera-facing crown extents. `content` lists the classes present
  (`ground`, `building`, `vegetation`, `prop`), not separate delivery queues.
  An optional `geometric_error_m` is a measured conservative error to the
  resident fallback, never a tile diameter or a claim about source accuracy.
  `canonical_building_error_m` maps canonical building indexes to the
  conservative diameter of the union of their decoded coarse and detail
  envelopes. A tile-wide bound is emitted only if every represented object
  has a coarse fallback. Vegetation, context buildings, terrain detail and
  props must not inherit the canonical building error. Legacy manifests
  still use the original cell and conservative terrain/building height band.

### Author labels

`labels` is an optional array independent of binary geometry:

```json
{"text":"Example Avenue","kind":"way","at":[118.9,32.1,-2.4],"tier":1,"bearing":86.2}
```

`text` is the authored name. `at` is **[WGS84 longitude, latitude, local
height in metres]**, not the projected indoor-anchor vector. `bearing` is an
optional local line tangent clockwise from true north, modulo 360°; omit it on
area labels. `tier` is an integer 1 (highest), 2 or 3 (lowest); no client font,
cutoff or other visual behavior is part of this format.

Compiler defaults are deterministic. Same-name line fragments are noded and
joined on their shared geometry; no new connector is drawn. After joining, omit
chains shorter than 60 m and place centered anchors approximately every 180 m.
Suppress candidates within 60 m of retained same-name anchors on other
neighboring chains, never a successive anchor of the same chain. Tier 1 ways
are motorway/trunk/primary/secondary; tertiary/residential/unclassified/living
streets use tier 2, other named local ways tier 3. Bearings use WGS84 geodesic
azimuth along the way.

Named polygons use an interior point in their largest polygon component and
sample the appropriate local land or water elevation. `kind` is `water`,
`green`, `sport`, `surface`, or `context`. Large water areas (at least
10,000 m²) use tier 1; other water areas at least 2,500 m² use tier 2.
Green areas at least 10,000 m² and sports, surfaces or context footprints at
least 5,000 m² use tier 2; smaller areas use tier 3. Names such as mountains or
institutions appear only if present on an eligible authored area. Canonical
buildings and campus POIs are not repeated in `labels`. Coordinates are
rounded for storage, not to claim survey precision.

## Byte transport

Every section descriptor gives a zero-based compressed byte `offset`,
compressed `length`, and exact decoded `raw_length`. Compressed lengths are
2 bytes through 32 MiB and decoded lengths are 32 bytes through 32 MiB. Sections
are contiguous in eager, palette, then chunk order and cover the file exactly.
Each span is one complete 32 KiB-window **raw DEFLATE** stream using no shared
dictionary or zlib/gzip envelope. The writer uses zlib level 9 and default
strategy. Readers reject truncated and concatenated streams, trailing bytes,
and wrong decoded sizes.

Fetch eager first. A client streaming a span uses a single
`Range: bytes=<offset>-<offset+length-1>` and checks 206 and the matching
Content-Range. Do not add HTTP Content-Encoding to the pack; it would alter
offsets. The manifest may be independently HTTP-compressed. A bounded client
may also validate the entire pack from a full-file response.

## Decoded NJTS section

All fields are little-endian. Counts and offsets below index entries unless
noted otherwise.

```text
Header (32 bytes)
  char[4] magic = NJTS
  u32 meshes, instances, vertices, indices
  u32 reserved[3]
Mesh (24 bytes; repeated meshes times)
  u32 first_vertex, vertex_count, first_index, index_count
  f32 scale
  u16 material
  u16 flags: bit 0 = palette mesh
Vertex (16 bytes; repeated vertices times)
  i16 x, y, z       mesh-local metres after multiplication by scale
  i8 nx, ny, nz     normals
  u8 ao            255 means no attenuation
  i16 u, v         local procedural coordinates, unit 1/64 m
  u16 reserved
Index (u32; repeated indices times)
  vertex index relative to the mesh's first_vertex
Instance (32 bytes; repeated instances times)
  f32 x, y, z      local world translation in metres
  i16 qx, qy, qz, qw   signed-normalized quaternion, XYZW
  u16 mesh         global mesh number within this section's view
  u16 building, room   manifest indices, 0xffff means absent
  u16 flags        bit 0 coarse shell; bit 1 context building; bit 2 physical support only
  u32 reserved
```

Mesh indices 0 through P−1 refer to the shared palette, where P is
`palette.count`; remaining meshes use P plus the mesh index within their own
section. An eager range requires no palette. The palette has no instances and
its meshes set bit 0. An eager section supplies the initial ground and the
coarse shell of each canonical building. Details are partitioned in 128 m
chunks, and a valid chunk only retires coarse shells listed for that chunk.
A multi-material component references separate meshes with one common
transform. Context shells/glazing have no canonical building/room ID and share
a ground-reference instance Z. Roads, bridges, landscape props and vegetation
do not set the context bit.

## Walking support

New scene compilers declare `"ground_support":{"format":"heightfield-walk/1"}`.
It denotes one authoritative surface in local projected XYZ metres: the surveyed
or authored terrain, less registered water, unknown wet regions, voids and
at-grade solids, with explicit physical structures (e.g. a ramp, a flight of
stairs, or the deck of a registered bridge). Water is not an obstacle filled by
an opaque surface: islands and genuinely open passages preserve dry support,
and no height is extrapolated outside the source domain. Explicit height
changes retain both levels on their boundary; no averaging across risers.

Only an **eager** instance with flags exactly `0x0004`, both IDs `0xffff`,
identity quaternion, and a positive-area, upward, eager-local non-palette mesh
carries this geometry. Vertex indices are welded on the final transport grid;
the reference compiler uses an exact 1/128 m binary lattice, ≤3.907 mm of
rounding per coordinate, uniformly across tile boundaries. Visual materials,
paint, inlays, vegetation, screen-space errors, resident chunks, and rendering
order never add, remove or raise support. The otherwise-required material index
is unused for physics; the instance is not drawn, picked, used as a camera
occluder, or included in visible scene bounds. Optical terrain/reference rays
may separately see rendered relief or water; they do not define where a foot
can stand.

A missing declaration allows a pre-contract pack to be displayed, **not** to
supply walking support from visual meshes. A declaration without valid support
is an error, not an instruction to synthesize a flat plane.
Pair packs containing bit 2 with a support-aware renderer; older
renderers do not recognize the hidden flag.

## Renderer boundary

Renderers consume only the bundle, plus camera, time and presentation inputs.
A camera is local position, camera-to-world XYZW quaternion (−Z forward, +Y
up), vertical field of view and viewport size. Room lighting and pick
association use canonical manifest indices. Native headless runs accept a
camera, ISO time and PNG output; the benchmark records first frame, transfer,
average/P95 frame time and drawing work separately. The compiler does not
specify renderer materials beyond the material inputs defined above.

### Optional baked ground lighting

`baked_ground_light` is an optional immutable ambient sky-visibility field.
Older manifests omit it and render as before. It derives from the compiler's
authored terrain and building-form solids, not from imagery. It is not a player
collision surface and does not replace the time-varying direct-sun cascades.

- `format`: `twin-ground-sky/1`.
- `size`: integer `[width,height]` in `1..128` per dimension.
- `bounds_m`: local `[west,south,east,north]` in metres, taken at raster
  edges. Texels are sampled at cell centers. Rows run south to north and
  columns west to east.
- `grade_m`: receiver elevation `[min,max]` in the same local datum.
- `rg8_hex`: exactly `4*width*height` lowercase hexadecimal characters.
  Each texel has two interleaved unsigned normalized bytes: diffuse
  sky visibility (255 = unobstructed) and receiver grade (0 = min, 255 = max).
  Constant receiver grade encodes as 0.

Runtime interpolates both channels and feathers at the boundary, near-ground
height and upward normal. Far from the ground (for example on roofs) and
at full night the field is neutral. The maximum real texture is 32,768 bytes and the uncompressed
hex payload is at most 65,536 bytes, excluding fixed descriptor overhead.
