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
within the actually compiled paving. It goes in detail chunks, not the
eager walking mesh. With neither option present, the output is unchanged.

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
