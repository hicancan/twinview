# Detail streaming and residency

The 128 m delivery grid contains detail-ground layers (e.g. painted lines and
trim), canonical building refinements, context shells, vegetation and props.
The camera frustum and stable manifest priority feed the existing Range
coalescer and two-credit bake worker. Ranges and decoded candidates that are
no longer useful are discarded; already prepared messages still release their
credits in producer order. During input no uploads or eviction are attempted.
Each RAF drains only until the existing refresh deadline or its caller's
earlier deadline; after paint a real idle turn may do one small operation.

The browser has two independent detail-residency limits (64 MiB CPU
geometry/support and 48 MiB GPU buffers by default). Admit at allocation,
including the pending tile; evict the lowest-priority resident only if the
higher-priority tile will fit, with offscreen residents first. Reject a
too-large tile without looping in the same view. Abort a partial upload
when it leaves view. The evicted tile can be downloaded again on revisit.
Resident count and geometry charges, reserved compressed ranges, downloaded
prepared transfers, and staging charges are distinct counters. They exclude
the base scene, render targets, worker heap, WASM allocator capacity, driver
overhead and resources still referenced by submitted draws; they are not an
RSS/VRAM measurement.

Removing a prepared tile removes its detail picking geometry and supplemental
route support, reinstates its canonical coarse mesh and coarse roof position,
and preserves existing user masks and room state. Vegetation/context shells
and decorative ground detail without coarse equivalents can disappear when
not resident; the eager land, water, walk support and coarse canonical
building envelopes stay available. Full-resolution DEM remains eager in
this format: independently streaming replacement terrain meshes and their
seam/error data is further work. Native loaders consume the shared visibility
envelopes but do not use the browser Worker residency policy.

## Reproduction

- `node --test tests/detail-priority.mjs tests/detail-stream.mjs tests/stream-residency.mjs`
- `cargo test --locked --lib`
- In `compile`: `uv run --locked python -m unittest discover -s tests`.
- Compile a pinned author-source checkout with both `c86ca37` and this
  compiler using the same pinned Python dependencies. Run
  `python -m twinview_compile.audit_stream NEW --baseline OLD` (with the new
  compiler on `PYTHONPATH`). This independently decodes wire vertices and crown
  proxy extents and reports missed bounds, ownership-cell overflow, strata
  coverage and bundle size; the wire geometry bytes must remain identical.
