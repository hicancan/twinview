# Xianlin woodland evidence

Map source: `hicancan/njupt-map` commit
`8b750586f836b19cb1b693770b3b9b294c3e9f6c`. The normalized geographic
evidence fixture is a **separate ODbL-1.0 database**: © OpenStreetMap
contributors, https://www.openstreetmap.org/copyright. The compiler and
geometry generation code retain the repository's AGPL-3.0 license. This
fixture does not install a default campus layer inside the engine; see
[reproduction](../../compile/VEGETATION.md) to opt in via a site author tree.
Do not substitute this historic sample for a live map update.

The official API snapshot covered 118.9195078,32.1069381 through
118.9305071,32.1237469, observed 2026-12-04. It contained **zero tagged
individual trees or tree rows**. The fixture has four mapped wood ways and
one completed wood relation. A second relation also tagged as a sports pitch
was held, and the completed relation did not yield a clear candidate inside
the campus. It is incorrect to infer 1,444 observed trees, species, or heights:
1,444 model positions were deterministically sampled within the mapped forest
geometry and cross-checked in the actual palette-encoded pack. Legacy
roadside and landscaped-zone positions remain illustrative.

- Baseline pack: 4,109,054 bytes; with inventory: 4,128,298 bytes.
- Pack plus manifest: +19,574 wire bytes. Decoded chunk demand: +82,312 bytes.
- First-scene download section: 377,199 bytes in both. The binary SHA changes
  as the palette count reindexes eager local meshes; normalized material,
  mesh, instance and decoded geometry hashes match.
- All 1,444 evidence-linked anchors survive in shared-palette foliage. Maximum
  anchor distance outside the source woodland polygons, at wire f32
  precision: 0.000000 m. This measures polygon containment only.
- One cold Linux Python compile each: baseline 41.64 s and 388,632 KiB
  process peak RSS; inventory 39.34 s and 393,476 KiB. Wall time was not
  controlled for shared host load; these are compiler, not renderer numbers.
