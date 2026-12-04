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

