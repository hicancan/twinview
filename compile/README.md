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
