# Evidence-linked vegetation (author opt-in)

The site supplies `landscape/vegetation.geojson` in the same WGS84 map
coordinates as its other author data. Do not add site-specific coordinates or
license-restricted reference assets to the renderer. The old illustrative
planting profile is unchanged when this file is absent. A generated woodland
or tree row is **not a tree inventory**: a source area/line controls candidate
locations, and its individual stems and dimensions are unobserved. A mapped
tree node preserves the upstream coordinates to the pack's f32 precision; it
does not claim field-survey accuracy. Every reported alignment distance uses
the actual pack-coordinate unit (metres), not source-image pixels.

Supply a GeoJSON FeatureCollection; a feature has an exclusive ID, kind,
public provenance and optional source tags:

```json
{
  "type": "Feature",
  "geometry": {"type": "Point", "coordinates": [118.925, 32.115]},
  "properties": {
    "id": "osm/node/123",
    "kind": "tree",
    "source": {
      "provider": "OpenStreetMap",
      "id": "osm/node/123",
      "license": "ODbL-1.0",
      "url": "https://www.openstreetmap.org/node/123",
      "revision": "1"
    },
    "tags": {"genus": "Ginkgo", "height": "10 m", "diameter_crown": "5"}
  }
}
```

The numbers and node above are only a shape example, not campus source data.
Supported kinds are `tree` (Point), `tree_row` (LineString/MultiLineString),
and `wood` (Polygon/MultiPolygon). Input OSM wood relations must form complete
outer/inner rings, and a contradictory sports/playground tag is held with a
reason. Place fixed legacy tree entries first, then mapped tree points and
rows, then reference-calibrated legacy rows/greens. Place coarse woodland
samples only in the remaining gaps: an area outline alone is not a reason
to override a calibrated planting palette. The campus perimeter and existing
road/building/water/sports/paving clearance rules are shared. Blocked observations stay in the report, not at a
made-up displaced position.

Only Ginkgo, Cinnamomum and Salix tags select the corresponding tree visual
profiles; otherwise use the neutral broadleaf silhouette without claiming a
species. Optional valid metre tags choose a finite height/crown class and
record class error rather than claiming reproduction of an exact size. Tree
bases sample the existing author terrain. Crown and trunk meshes are shared
in the existing NJTS streamed palette; the engine renders palette foliage
using its instanced canopy path, with trunk geometry in the ordinary batch.
This does not add an eager payload section, a per-tree image, or new wire
fields. The manifest's optional `attributions` entry has a source link and
license; an app displaying these data must surface OSM attribution and comply
with ODbL distribution terms for the data. This branch does not change hosts' UI.

## Rebuild an inventory

Retain the exact public OSM XML, extraction window and any missing OSM
multipolygon members fetched using the official API. A supplement cannot
replace an existing element with a different OSM version. Do not redistribute
unrelated full API records with this pack.

```sh
curl -fLS 'https://api.openstreetmap.org/api/0.6/map?bbox=118.9195078,32.1069381,118.9305071,32.1237469' -o xianlin.osm
curl -fLS 'https://api.openstreetmap.org/api/0.6/relation/2547932/full' -o wood-2547932.osm
PYTHONPATH=compile/src python -m twinview_compile.vegetation_osm \
  xianlin.osm vegetation.geojson --supplement wood-2547932.osm
```

The output records exact input hashes. Later API requests may return different
revisions, so use a saved snapshot for exact reproduction. Install the
normalized `vegetation.geojson` into a **disposable** map-source working
copy and compile before/after, against the same compiler commit:

```sh
# From the njupt-map checkout, using the twinview compiler and dependencies.
PYTHONPATH=/path/to/twinview/compile/src python -m src.twin --out out/before
cp /path/to/vegetation.geojson twin/landscape/vegetation.geojson
PYTHONPATH=/path/to/twinview/compile/src python -m src.twin --out out/after --world-report out/after-world.json
# From the twinview checkout:
PYTHONPATH=compile/src python tools/check-vegetation.py \
  --before /path/to/map/out/before --after /path/to/map/out/after \
  --world-report /path/to/map/out/after-world.json --receipt /tmp/vegetation.json
```

Use the same registered camera, dimensions and lighting on both packs. A
rendered comparison does not show tree-specific photo error unless tree
control points or a ground survey were independently collected. Pack byte
counts and offline Blender timing are not a browser/Android/Windows frame
benchmark; record production runtime numbers separately.
