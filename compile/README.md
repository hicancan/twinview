# twinview-compile

Python 3.12 author-scene compiler. The core turns a caller's projected author
layers, vocabulary and component grammars into the [twin pack contract](../format/README.md).
It neither locates a campus checkout nor loads reference observations.

Use `twinview_compile.compiler.compile_scene` with local metre projection,
WGS84 inverse, named authored feature layers, building forms and author grammar
directory. The caller may supply its terrain-preparation and indoor anchor
mechanisms; the compiler does not need that caller's package installed.
Site-specific materials, component presets, classifications, sign outlines and
terrain attribution are supplied by the caller instead of shipped as a dataset.

Run the compiler tests from the repository root:

```sh
uv run --project compile --locked python -m unittest discover -s compile/tests -v
```

The repository's AGPL-3.0 license applies.

The optional `terraced_atrium.entrance_detail` block in a site grammar can
bevel the front edges of existing treads and separate the existing entrance
glass into framed leaves. It does not establish new openings or levels.
Optional forecourt `edging` selects named mapped verges and widths, only
within the actually compiled paving. Without a physical paving partition the accent goes in detail chunks. A site
that supplies `ground.paving_partition` instead assigns it to a material
region of the single dry support, with no invented vertical step.

## Physical paving

A scene can compose site-authored plaza bounds, a mapped promenade perimeter
and chained forecourt rails with `paving.build_paving`. The policy names the
field/inlay materials, ordered zone roles, polygon reserve layers, and material
classes for a standalone carriageway audit. In an assembled scene pass the
authoritative road layout's `carriageway`, then clip walkway ownership against
the result's `footprint`. Pass the result as `exact_paving` to `ground.tiles`
and the actual emitted road footprint as `road_footprint`. Dry field, inlay
and narrow trim share the terrain elevation and partition the same geometry;
ordinary simplified base-map faces are cut after generalization to prevent
double coverage. Paint strokes are a separate non-support layer. All geometry
is in the caller's local projected metres; no per-site coordinates live here.

### Exterior changes of level

The site supplies a list of `entry_transitions` and its projected source forms.
Resolve them with `entry_transitions.resolve`, then `tie_to_grade(terrain, entries,
footprints, waters)` in the terrain builder. The building base and exposed approach
share this terrain datum. Each row has an `id`, owning `building`, `kind`
(`steps`, `curb`, `ramp` or `threshold`), `material`, `width_form`, `threshold_form`,
outward cardinal `facing` or inward azimuth `inward_bearing_deg` (clockwise from
projected north), `count` (one unless stairs), and distances in metres:
`run_m`, `rise_m`, `landing_m`, `nosing_m` and `approach_blend_m`. A ramp
is continuous and has no nosing. Positive U is uphill. The outer edge of the
threshold form determines the platform end; its opposite, lower end is derived
from the listed stations. An optional `replace_forms` list suppresses **only** explicitly superseded
coarse solids (including a mapped stacked cap, if present). Each must be wholly
inside the width form; adjacent real portals, canopies and rooms are not inferred
from overlap, and the width reference is not suppressed implicitly.

Approach grading tapers to the surrounding original surface, rejects protected
building/water overlap, and never opens a door or edits a route. The exterior
structure is visible as an eager non-building mesh. Source tags without dimensions
are insufficient to generate measured geometry or infer accessible passage.
Terraced architectural decoration references this registry via `entry_transition`;
paint, handrails and glazing remain in their architectural detail chunks.
The optional forecourt `edging` is a visual trim, not an elevation.

The physical compiler calls `Transition.support_profile(base_z)`. Use its
`hole` (precise toe–threshold polygon) to remove the ordinary height field in
this footprint, even where the display has a 5 cm backing at the toe. Then use
each `(Polygon, (ox,oy,oz,dz_dx,dz_dy))` in `faces` to emit the true top into
the walk field: `z=oz+dz_dx*(x-ox)+dz_dy*(y-oy)`. XY is projected metres
relative to the manifest origin, Z is site vertical metres, not height above a
previous stage. Faces go from the toe, over the full authored step treads or
real ramp, to the upper landing. `nosing_m` is an ornamental display bevel,
not a second physical ramp; changing it cannot alter a foot's height. Adjacent tread boundaries can have
distinct Z values: don't average or bridge a real step. `edges` are immutable
`(LineString, lower_z, upper_z)` riser descriptors, not extra walk faces.
The display and this contract use the same structural stations. The physical
contract never reads a material, visible triangle, skirt, colour, paint seam,
door leaf, or level of detail. A threshold row is a **measured or authored**
single raised surface; it neither identifies a door opening nor grants indoor
passage or clearance. Keep protected water/voids and building apertures in
their own existing contracts.

## Optional baked ground lighting

For an author adapter that opts in with `baked_ground_light=True`, the compiler
also derives a bounded RG8 diffuse sky-visibility map from the same local
terrain and authorised building-form polygons/roof heights. The compiler
samples 16 azimuths within 80 m, with an outside-field halo. It uses a visible
column envelope; it does not model overhang transmission, reflected light,
species-specific canopy opacity, or photograph-derived textures. The field
only modulates ambient near the ground, so current-time direct shadows still
come from the renderer's cascades. Unmodified adapters retain the legacy
pack. See [the wire contract](../format/README.md#optional-baked-ground-lighting).

The following proof builds once from an unmodified njupt-map checkout and
uses byte-identical geometry, camera and time for both images:

```sh
PYTHONPATH=compile/src uv run --project compile --locked --extra diagnostics python \
  tools/bake-ground-proof.py --map /path/to/njupt-map --out results/bake-proof \
  --renderer /path/to/render
```

Add `--bench` for paired native frame times with completed GPU work. The proof
records author revision, shared geometry SHA-256, texture/download bytes,
quantization error against the authored terrain, image difference and native
process peak RSS on Linux. These are not field-survey or phone benchmarks.
