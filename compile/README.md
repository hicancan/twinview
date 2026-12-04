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

### Exterior changes of level

The site supplies a list of `entry_transitions` and its projected source forms.
Resolve them with `entry_transitions.resolve`, then `tie_to_grade(terrain, entries,
footprints, waters)` in the terrain builder. The building base and exposed approach
share this terrain datum. Each row has an `id`, owning `building`, `kind`
(`steps`, `curb` or `ramp`), `material`, `width_form`, `threshold_form`,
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
structure is transmitted once, as an eager non-building mesh: what is rendered
is what the outdoor walker stands on. Source tags without step/ramp dimensions
are insufficient to generate measured geometry or infer accessible passage.
Terraced architectural decoration references this registry via `entry_transition`;
paint, handrails and glazing remain in their architectural detail chunks.
The optional forecourt `edging` is a visual trim, not an elevation.
