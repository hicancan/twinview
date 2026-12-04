# Xianlin campus axis: repeatable headless replay

This is a Twinview laboratory harness, not a StuDev interface or a deployment.
The input is the compiled `njupt-twin/2` payload from a single pinned
[njupt-map](https://github.com/hicancan/njupt-map) checkout. The benchmark
takes geometry from its authored layers, with map data attribution
[© OpenStreetMap contributors (ODbL)](https://www.openstreetmap.org/copyright).
No photo or video assets enter the replay. The scene's elevation source and
limitations remain in [njupt-map’s terrain provenance](https://github.com/hicancan/njupt-map/tree/main/bindings/terrain).

## Freeze the route and camera

Run in the renderer checkout with Python 3.12+, Rust, and a compiled scene:

```sh
DATA=/absolute/pack
MAP=/absolute/njupt-map
OUT=/absolute/axis
mkdir -p "$OUT"
python benchmarks/axis/route.py --map "$MAP" --map-revision "$(git -C "$MAP" rev-parse HEAD)" --out "$OUT/route.json"
cargo build --release --locked --bin render
target/release/render --data "$DATA" --axis "$OUT/route.json" --axis-pass plan --out "$OUT/plan"
python benchmarks/axis/audit_route.py --map "$MAP" --route "$OUT/route.json" \
  --poses "$OUT/plan/poses.json" --manifest "$DATA/manifest.json" --out "$OUT/route-audit.json"
```

Use the exact same plan for both web builds. The render binary resolves WGS84
into the pack-local UTM coordinates, follows the authored south gate →
Dingxin Avenue → south library entrance route, and samples the same packed
terrain mesh used by the renderer. The first pose is the gate's nearest mapped
walkable path point, not a guessed façade coordinate. The library pose ends 4 m
short of the door. The eye is 1.68 m above ground and the ascent ends at a true
500 m above the local surface. `poses.json` freezes every explicit camera,
lens, elevation and keyframe. The movement is an accelerated 40 s route
timeline (16 s + 16 s walk, then 8 s ascent), not a human walking speed. Default
sampling is 12 route poses per simulated second; the renderer takes its own
measured wall-clock time to draw them. `--axis-hz`, `--width` and `--height`
must be identical for comparisons. Following this scripted route is not a
test of interactive movement controls or collision.

The independent audit uses PyProj + Shapely for route lateral error and
2D building-footprint intersections. Packed-ground height agreement is not
a survey error. Building likeness, roof and window conformance require
separate geometry/source evidence from the asset lanes.

## Measure on the same device

Use Pillow, NumPy and psutil for the collector. Build the harness commit into
each revision (cherry-pick the harness commit onto an isolated checkout if
necessary, never into main). For Web builds, the harness uses the production
loader, Worker, frame loop, streaming, and rendering code. The two private
test environment overrides provide the same raw pose at the prepare boundary
and freeze animation time. They are not exposed by the public attach API.
Use separate output directories for native and browser clocks:

```sh
python benchmarks/axis/report.py --data "$DATA" --route "$OUT/route.json" --out "$OUT/native" \
  --native baseline=/path/to/baseline/render --native candidate=/path/to/candidate/render \
  --renderer-revision baseline=FULL_BASELINE_HARNESS_SHA --renderer-revision candidate=FULL_CANDIDATE_HARNESS_SHA

# build-web.py --library-only --out BASE_SITE and CANDIDATE_SITE for the two builds.
# Node 22+ and installed local Chrome/Chromium. Select --backend gl for a matched GL comparison.
python benchmarks/axis/report.py --data "$DATA" --route "$OUT/route.json" --out "$OUT/browser" \
  --chrome /path/to/chrome --poses "$OUT/plan/poses.json" \
  --browser baseline=/path/to/base-site --browser candidate=/path/to/candidate-site \
  --fixed-raster baseline --renderer-revision baseline=FULL_BASELINE_HARNESS_SHA \
  --renderer-revision candidate=FULL_CANDIDATE_HARNESS_SHA
```

- Timing is a separate pass without screenshots. Native records per-frame CPU,
  synchronous fenced draw and overall frame, plus compressed pack reads and
  renderer geometry-buffer bytes. Browser records each rAF interval and the frame
  callback CPU cost, plus internal raster and geometry residency where the
  measured build provides them. Browser HTTP body bytes from the cold isolated
  server include the production asset bodies (WASM, JS, 206 pack ranges) and
  separately count test harness assets. Unioning exact 206 ranges separates
  new compressed pack coverage from repeated bytes. Application-consumed
  bytes and bodies fully served can differ when shutdown aborts a request's
  consumption. These counts exclude response headers and any
  aborted bodies. Do not compare native and browser frame numbers directly.
- `memory.json` records sampled peak process-family RSS at approximately 20 ms.
  This is not exact peak physical RAM, JavaScript heap, or VRAM; shared pages
  may be counted in multiple processes. Renderer target and geometry bytes,
  where reported, are known allocation estimates, not system VRAM telemetry.
- Each visual probe holds the exact pose, lighting, and animation clock. The
  static camera sees eager→streamed detail. A signed temporal reversal score
  measures pixels whose luma rises then falls, or vice versa, above 3 code
  values in consecutive captures. One-way changes have a separate pop fraction.
  This avoids labeling camera motion or wind/water animation as flicker; a
  low score does **not** prove no moving-camera shimmer. Native deliberately
  caps the diagnostic visual pass at one chunk per sample, not the timed
  streaming path. Browser probes run on a fresh camera with their own adaptive
  history and fixed step/paint synchronization. Keyframes are separate from the
  timed pass (browser checks a short, capped stability window, not a promise that all
  optional tiles were loaded). Browser builds without residency introspection
  only show traffic/chunk-count stability, not a confirmed empty queue.
- `report.json` records data/route/pose hashes, renderer binary or site hash,
  adapter, and per-variant temporal scores. The collector refuses to compare
  mismatched pack, authored route, pose, viewport, clock, browser and backend.
  `contact-sheet.png` aligns the four camera landmarks by column. For valid
  timing A/B, use the same hardware, same browser version, same power state,
  serialized runs and preferably repeated cold runs; note any driver or
  concurrent workload difference. These results are not Android hardware
  measurements or proof of three-host integration.

To schedule timing pairs before taking their screenshots, invoke
`browser.mjs` with `AXIS_RUN_PASS=timing` and subsequently `AXIS_RUN_PASS=visuals`
against the same output directory, `AXIS_ROUTE` and full
`AXIS_RENDERER_REVISION`. Use `--completed label=folder` to combine these
receipts. The `report.py --browser` wrapper additionally measures process
memory; a separate capture without a memory file is reported as missing, not zero.

Test the metric and reference handling with
`python -m unittest discover -s benchmarks/axis -v` and
`cargo test --locked --bin render`.

## Regional aerial acceptance (separate from the 500 m route waypoint)

`xianlin-overview.json` registers both summit bodies against the pinned
Copernicus GLO-30 regional grid. The source extents are DEM peak components,
not map placename markers; the fixture records how they were selected. With
the compiled regional pack, fit an oblique overview above 500 m and independently
check the entire sampled footprints, campus extent, terrain-only line of sight
to the packed peaks, and actual packed altitude at each DEM reference point.
The expanded 25 m contour retains the surrounding shoulders, including the
part of Ding Shan outside its summit-search window:

```sh
python benchmarks/axis/overview_source.py --map "$MAP" --check benchmarks/axis/xianlin-overview.json
```

Then capture the overview:

```sh
render --data "$DATA" --overview benchmarks/axis/xianlin-overview.json \
  --width 1280 --height 720 --out "$OUT/regional" --time 2026-06-21T10:00:00+08:00
python benchmarks/axis/overview_receipt.py --data "$DATA" \
  --fixture benchmarks/axis/xianlin-overview.json --run "$OUT/regional" \
  --renderer-revision FULL_RENDERER_SHA
```

Use `--overview-pass plan` to audit placement/heights without a GPU. The
rendered output includes the native readback PNG and a separate labelled copy
of the same bytes (the raw PNG is not annotated). On a second pack, reuse
the first `overview-camera.json` with `--overview-pose` to enforce a
same-camera comparison. An in-frame mapped body can still fail altitude
agreement and is **not** accepted as a preserved mountain on those grounds.
