# Xianlin spine: street and light evidence contract

The authoritative comparison pairs the public `njupt-map` scene at
`8b750586f836b19cb1b693770b3b9b294c3e9f6c` with Twinview baseline
`c86ca37d459a2284a80490164445e8faca81e0b4`. A later source revision is
allowed only when explicitly recorded; compare like with like.

- Use the existing NJTS v2 scene origin: EPSG:32650, projected East/North
  metres minus the manifest origin, local Z relative to EGM2008 33.5 m.
  Source GeoJSON coordinates are WGS84 longitude/latitude, never GCJ-02.
- Preserve canonical feature, building, and room IDs. Keep map observations,
  authored evidence, source-backed inference, and illustrative/synthetic
  objects distinguishable. An OSM polygon supports an extent, not a
  surveyed tree trunk or species. An OSM way supports a corridor, not an
  individually surveyed road lamp. Size defaults are not measurements.
  Never infer provenance from a plausible-looking render.
- Source pins include upstream commit or snapshot SHA-256, license and
  attribution. The map source's `LICENSES.md` and terrain notice
  `bindings/terrain/README.md` apply to produced works. OSM-derived exports
  retain © OpenStreetMap contributors and the ODbL reference. Scene
  material and texture rules must not bundle private calibration images.
- The placement ground and any baked receiver sample the same terrain.
  The solar driver consumes a zoned instant and the manifest's true
  longitude/latitude. Keep direct shadows time-dependent; baked ground
  occlusion is diffuse, not an assertion about observed lighting.
- Timetables use canonical room IDs, no student/course metadata, and
  Asia/Shanghai calendar conversion at the importer/adapter boundary.
  Unknown/no feed is not evidence of a room being empty; a room-to-window
  association must be positively authored.
- Compare matching positions, UTC offsets, resolution, binaries, pack
  pins and rendering backend. Keep observed pixel registration separate
  from measured spacing errors. If independent point controls do not
  exist, report the error as unavailable rather than zero.
- Report compressed pack and actual streamed bytes separately, together
  with draw count, logical geometry memory, RSS and frame timing. CPU
  software-render timings are a regression signal only; Web and target
  Android/Windows hardware require their own captures.

`capture_pair.py` captures the same checked-in gate/library/shore positions
for baseline and candidate, and can also run the renderer's fixed orbit on
each. The two pairs of binaries and packs may be rebuilt independently;
receipt digests make accidental comparison with stale artifacts visible.
