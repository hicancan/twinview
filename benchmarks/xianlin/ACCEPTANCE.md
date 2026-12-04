# Xianlin northbound walk: independent release evidence

Status: **not signed**. Source inventory and harness unit tests only are
independently reproducible here. Example images, estimates, or developer
unit tests do not replace a matched capture or a platform receipt.

## Freeze comparison inputs

- Renderer baseline: `c86ca37d459a2284a80490164445e8faca81e0b4`; geospatial
  baseline: `8b750586f836b19cb1b693770b3b9b294c3e9f6c`. Record candidate
  renderer and map SHAs separately. Keep source file, pack, capture and
  binary SHA-256 digests in each evidence set.
- Map source anchors: authored `仙林/南门` as the spawn reference, authored
  `仙林/图书馆/entrance/03` as the arrival reference. Use the compiled
  walkable surface, not the gate coordinate as a guaranteed safe spawn.
  Source-only straight-line separation is 623.370 m, not walking distance.
  The packed ground uses projected UTM 50N east/north metres and an EGM2008
  zero point (33.5 m EGM2008), not WGS84 ellipsoid height or floor 1.
- Use the unchanged `benchmarks/night/views.json` gate, library, and shore
  1920×1080 cameras and comparison rectangles, and the unchanged
  `benchmarks/round2/teaching.json` overview as the initial high-view control.
  Add a fixed mid-spine eye-level shot only after snapping to the candidate
  navigable surface once; then use the identical pose and datum for base
  and candidate. Record any frame from outside the campus/terrain bounds
  as out of scope, not as a geometry proof.
- Existing comparison dates/times stay fixed for a regression. The locked
  June solstice fixtures exercise dawn, noon, twilight, late night. Add a
  winter-day axis-angle control and a real source timetable interval plus
  boundary/off-day/unavailable controls for the new functionality. Do not
  use simulated course data to claim actual occupancy.
- Freeze renderer/backend, resolution, DPR, input path, time, grade,
  lighting/room state, adapter/driver, detail stage, and cache mode for each
  pair. Use eager-vs-eager and streamed-vs-streamed, not one of each.
  Include scene hash, camera SHA and render settings in each raw receipt.

## What the reviewer checks

| Lane | Geometry / correctness evidence required | Matched visual & performance evidence |
|---|---|---|
| Vegetation | For every source-backed object, trace carrier feature + source identity; compute mapped XY residual and actual world-model vertical contact. Separately report reference-observed error only where stable features align to an independently held-out frame or survey; otherwise mark missing. Count inferred vs mapped placements and duplicates. Verify walk clearance and crown/size classes. Existing baseline fixed-point tree GeoJSON has zero features; its rules are not observed stems. | Gate, mid-spine, library in daylight: silhouettes and no walkway obstruction. Unique mesh/instance counts, bytes, draw calls, memory and frame times before and after. |
| Furniture | Compare confirmed positions to author-source features; with inference use labelled counts and corridors, not residuals against their own generated layout. Check cantilever/rail anchors, lights versus posts, clearance and no duplicates of base scene's lamp and library fixtures. | Gate and library before dusk and at night. Report category instance counts, draw calls and scene bytes; on/off lamp sample without regrading base. |
| Sun, sky and fog | UTC+08:00 and equivalent UTC produce the same vectors; compare angular residual to an independent ephemeris for several dated samples, especially horizon and winter noon. Near zenith compare direction, not unstable bearing. Terrain/sky elevation alignment is separate from solar ephemeris error. | Same-pack frozen night benchmark and daytime pixels; visual atmosphere is illustrative, not measured weather. Check horizon/occlusion, non-finite inputs, transparency layering and Web fallback. |
| Shadows and bake | Derive sample rays from known blockers and terrain datum. Rebuild identical bake twice; compare hashes. Check occluded/clear controls, missing atlas behavior, tile seam and color-space corrections. Keep photos out of baking inputs and runtime. | Same pose and time with/without baked input; acquire real runtime output, not only atlas PNG. Record extra wire, memory, upload and frame timing. An offline generator alone is not a renderer pass. |
| Schedule window lights | Check canonical room-to-pane linkage, half-open begin/end, overnight boundary, timezone, closed/off-days, stale/missing data. Never infer a room actually occupied from a published schedule. Prove unknown rooms do not illuminate adjacent rooms. | Use stable room-selected pane with its neighbor, no-lights baseline and window-pressed control. Run existing 3:1 relative luminance threshold. No source-student identity or timetable details outside authorized data. |
| Combined | Run provenance, native/Web format, baseline surface contact, walking and pack health checks after integration. Audit surfaces before labelling a count/full path. | Real gate-to-library path and overview on Web, Android and Windows; WebGL2 fallback case. Source comparison, screenshot and metrics are distinct gates. |

For registered external reference marks, the existing map terrain comparator
reports point-to-projected-edge RMS (plus P95 where supported), with one
frozen 1920×1080 camera and same held-out marks. Existing reviewed historical
road-edge RMS = 4.60 px, slope-foot path edge = 11.80 px, shore = 35.59 px;
these are not new runtime results, and no naked mountain silhouette IoU is
known. Do not publish the source photos, video stills or crops. Rendered
screenshots, input hashes and non-pixel measurements may be retained if the
output's own provenance and marks permit it.

## Reproduction

1. Run `python3 verify_xianlin.py source --map-repo map-reference --twinview twinview-review`
   against the pinned clones. Verify one inventory row per known anchor.
2. Export points from the compiled candidate into CSV header
   `id,scope,source_id,source_lng,source_lat,actual_lng,actual_lat`.
   Use actual rendered/serialized placement, not input copied into both
   fields. `scope` = mapped, reference, inferred, unknown;
   for the latter two leave source coordinates empty.
   `python3 verify_xianlin.py geometry points.csv` reports RMS/P95/max in
   metres separately, unscored empty/unobserved cases remain null.
3. Compile base and candidate from committed input snapshots; record build
   tools and artifact digests. For lighting regression, use the **same**
   compiled pack unless testing a pack change; run candidate and baseline
   captures separately on the same device. Use
   `python3 benchmarks/night/select_window.py --pack <pack-dir> --out <window.json>`
   and
   `python3 benchmarks/night/metrics.py --pack <pack-dir> --out <proof-dir> --baseline <render-a> --candidate <render-b> --with-window <window.json> --assert-gates`.
   Run the command from the twinview clone. Use the same candidate runtime
   and pack for geometry/path captures; preserve attribution in delivered views.
4. Collect at least three repetitions per candidate/base arm on each device:
   browser JS presented frame interval vs native `Device::poll` GPU completion
   are distinct metrics. Record p50/p95/p99, cold first frame, peak per-process
   RSS or device-appropriate resident measure, first-view wire body bytes and
   complete wire bytes. Keep actual net byte receipts separate from uncompressed
   manifest declarations. Linux software rendering is diagnostic only.
5. To compare receipts, create JSON with all keys in `verify_xianlin.py`'s
   `LOCK` and `METRICS`, plus `renderer_revision`, `scene_revision`,
   `pack_sha256`, relative `screenshot`, and the `runs` array of metrics.
   Supply approved per-metric regression percentage limits to
   `python3 verify_xianlin.py compare baseline.json candidate.json --max-p95-frame-ms-pct N --max-peak-memory-bytes-pct N --max-first-frame-body-bytes-pct N --max-full-wire-bytes-pct N`.
   Missing limits, unmatched receipts and untested platforms cannot pass.
6. Initial budgets to confirm before signoff: desktop target p95 ≤16.7 ms
   (one 60 Hz frame) on nominated hardware; Web fallback/Android provisional
   p95 ≤33.3 ms (one 30 Hz frame). Start candidate/baseline deltas at
   +10% p95/peak memory/eager wire and +15% full wire as **proposed** caps,
   not pre-approved allowances or a claim about users' devices. Existing night
   luminance gates take precedence and are unchanged. If recorded baseline
   already misses an absolute target, classify the target miss rather than
   pretending feature changes caused it. Report software-only separately.

## Hard stop conditions

No signoff if a lane has no committed/buildable runtime path, lacks an
agreed source/reference classification, relies on uploaded photos, cannot
rebuild when private observations are removed, has unmatched or missing
screenshots/perf, cannot link runtime work to exact reviewed SHAs, or
intentionally omits a platform without the owner accepting that release gap.
Do not call a conditional approval an implementation completion.
