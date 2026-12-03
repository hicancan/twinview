# Locked low-light rendering check

The figures measure display readability in the renderer, not photometry or
actual schedules. Use the same compiled `njupt-twin/2` payload with both
executables. The sample is synthetic rendered imagery; no observations,
maps from an external service, or flat city images are required.

`views.json` freezes three illustrative 1920 × 1080 views near the library,
south entrance and lakeshore, with façade, paved ground, asphalt, lawn, and
sky rectangles. Coordinates are half-open and multiplied by the recorded
scale. Do not move a rectangle to avoid a failing result. The calibrated
world's local height datum is already included in the camera files. The
times are 04:35, 05:45, 12:00, 19:26, and 23:00 China Standard Time on
June 21, 2026. The sampled contrast gate does not prove contrast at every
pixel, all weather, or all times; diffuse and emissive surfaces can overlap
in tone away from these views.

For each region, compare median display luma `Y' = .2126R' + .7152G' + .0722B'`
in 8-bit sRGB code values. Separately decode each channel with the sRGB EOTF
and compute median relative luminance `Y`, then the ratio
`(higher Y + 0.05)/(lower Y + 0.05)`. Both façade/ground and asphalt/lawn
must have a 1.35:1 linear ratio. The minimum median separation is 30 code
values for façade/ground and 24 for asphalt/lawn; the former 30/255 road
target is also reported separately. At 23:00 asphalt itself must be at
least 24/255 and the whole-frame
median must be at least 40/255. The dark grade must reduce whole-frame
median by 25–35% without failing another gate. The selected lit window
must be at least 3:1 vs the neighboring pane and vs the same pane unlit.

For the independent room check, `select_window.py` chooses adjacent higher
same-facade panes from distinct existing room links, and freezes the camera
and the centers of the actual meshes. Render both panes with only the
selected room switched on; the same framing with no rooms lit is the
control. For a reviewed run keep its generated classroom JSON and its pack
hash. It does not fetch room availability or claim actual occupancy.

```sh
# Pillow and NumPy are required by the scripts; the renderer is the usual release binary.
python select_window.py --pack /path/to/build/twin --out /path/to/review/classroom.json
python metrics.py --pack /path/to/build/twin --out /path/to/review   --baseline /path/to/old/render --candidate /path/to/new/render   --with-window /path/to/review/classroom.json --assert-gates
```

Check `metrics.json` for the payload and binary hashes, unrounded per-case
metrics, frame device, and full failure list. The `daylight` block compares
normal noon output pixel-for-pixel with the baseline. Grade is a display
only operation; solar direction, shadow generation, road lighting and the
emission state of the classrooms use real scene time. The cool early-morning
surface fill uses smooth solar-altitude weights, does not move the sun or
change visibility of the long cast shadows, and is zero for normal noon.
It does not count as a change of daylight grade or extend room/lamp hours. The cool ambient and
procedural opposition moon are illustrative rather than measured lighting.
Warm road lighting is derived from the visible ground material and grade
in the eager payload. A tiled shoulder selection puts low pools only on
already modeled paved areas, with no additional scene request; the local
illustrative lamps need not correspond to existing physical fixtures.

To exercise the native visibility buffer against a real adapter:

```sh
TWIN_VISIBILITY_GPU=1 cargo test --locked --test contract label_depth_readback -- --nocapture
```

The browser fixture in `tests/controls-browser.mjs` tests both browser
backends; `TWIN_TEST_FOCUS=f3` isolates the async label/time/grade checks.
The atlas reads the scene's hardware depth, not a redraw of coarse boxes.
