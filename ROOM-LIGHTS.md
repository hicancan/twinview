# Lighting from published classroom schedules

The renderer can consume **scheduled room use**, not physical occupancy or
manually drawn light locations. The existing scene marks only those packed
windows whose authored pane-to-room binding survives the same-floor wall,
courtyard and ambiguous-boundary checks in `room_windows.py`. The timetable
uses the same canonical room IDs. An unbound window is never assigned to a
nearest room, and a room with valid timetable data need not have a modeled
window. The shader already fades room emission with daylight.

## Build an interval-only snapshot

Pin a published campus release and read its `rooms/index.json` and one or more
`rooms/<term>/<date>.json` files from that same release. Use data you are
authorized to redistribute. Pass a matching `twin/manifest.json` to the
compiler, without unpacking, renaming or copying the underlying records:

```sh
python -B tools/room_lights.py --index room-index.json --manifest twin/manifest.json \
  --day 2026-12-01.json --day 2026-12-02.json \
  --out room-lights.json --report room-light-join.json
```

The compiler intersects campus room IDs marked `listed` with manifest rooms,
maps explicit published occupied period pairs to local minute intervals and
unions adjacent/overlapping intervals. Only date, canonical room ID and
interval boundaries are output. Course names and IDs, teachers, students,
classes and free-room lists are not copied. Source hashes and join counts
go in the separate report. Download bytes are the resulting JSON size; the
snapshot is separate from the scene pack and is not a first-frame requirement.

`twinview-room-lights/1` uses `Asia/Shanghai` date keys and local minute numbers
(exclusive end, start 0–1439, end at most 2880). An overnight event may
explicitly extend into the next local day. Each timestamp supplied by a host
must identify an RFC3339 instant with an offset. An explicitly published empty
date is dark, including a holiday with an empty feed; lack of a file is
**unknown**, not an invented holiday or closure. A known carry from the previous
date may still light its one room until its explicit end. When no schedule
or a date is unavailable, unmatched and unknown windows render unlit; prior
date lights never persist unless their interval actually crosses midnight.
The feed has evidence for scheduled use only, so unlit is not a claim of
physical availability.

## Host calls

- Web: call `renderer.setRoomLightSchedule(json)` and use existing
  `renderer.setTime(Date)`. `roomLightStatus(id, time)` returns `lit`,
  `dark` (published, no scheduled use), or `unknown`. Pass `null` on missing
  or unavailable schedules. The standalone preview can load an adjacent
  `room-lights.json` with `?room-lights=schedule`; no synthetic fallback is
  activated. `?room-lights=demo` is explicitly illustrative.
- Android host: pass optional interval JSON and RFC3339 time to
  `setRoomLightSchedule`, then update the instant using
  `updateRoomLightSchedule`. The host owns the files and the clock.
- Windows native: use the additive `twinview_native_set_room_light_schedule`
  and `twinview_native_update_room_light_schedule` bindings. A zero-length
  schedule clears existing emission.
- Calling any existing manual lights/occupancy setter opts out of automatic
  scheduling. This keeps map overlays backward-compatible. Invalid schedule
  replacements fail without modifying the running schedule; a host which
  wants to discard an old schedule after upstream failure can clear it
  explicitly. Repeated minutes or unchanged results do not trigger geometry
  or scene-pack reloads; changed emission goes through the existing GPU entity
  flags. None of these APIs changes a StuDev integration.

## Reproduce a matching-camera comparison

Use a pinned real release payload with the schedule snapshot described above.
The selector examines actual packed pane positions and room tags and chooses a
same-facade pair with different schedule states. Its fixture records the pack
and schedule SHA-256, original scene-metre pane centers, camera and sample ROIs.
No observed window positions or field photographs are embedded.

```sh
python -B benchmarks/night/select_window.py --pack twin \
  --building 仙林/教4 --schedule room-lights.json \
  --time 2026-12-01T18:30:00+08:00 --out window-fixture.json
python -B benchmarks/night/schedule_metrics.py --pack twin --render target/debug/render \
  --fixture window-fixture.json --schedule room-lights.json --out window-proof \
  --bench-seconds 12 --assert-gate
```

The shot pair compares schedule enabled with schedule absent at a fixed
camera/time; a 3:1 display-relative luminance ratio is required against both
the neighboring unlit pane and the same pane in the control. Geometry does not
change. The performance pass uses the same view at half screenshot resolution,
waits for each frame to complete, and records p95 frame interval, Linux peak
RSS and snapshot bytes. A software renderer run establishes reproducibility,
not an Android or Windows device performance claim.

The included screenshot pair uses published release `v5-r20261204083332009`
on 2026-12-01 at 18:30 CST (room 教4-405 scheduled, neighbor 教4-406 not
scheduled). It is generated from the released scene, not a photograph:
schedule at left and no schedule at right. The source pack hash is
`e62465c133c6b8923969c578924af8682354a71124f970f549cdaecafbedf3bf`.
The two relative luma ratios were 19.30:1 and the neighboring ROI median was
unchanged on the software Vulkan adapter.

![Teaching building 4 paired schedule / no schedule captures](benchmarks/night/proof/window-schedule.webp)

Scene composition: hicancan / njupt-map (CC BY 4.0). Spatial source:
© [OpenStreetMap contributors](https://www.openstreetmap.org/copyright),
[ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/). Elevation source:
Copernicus GLO-30, with its [notices and provenance](https://github.com/hicancan/njupt-map/blob/8b750586f836b19cb1b693770b3b9b294c3e9f6c/bindings/terrain/README.md).
The image is a Twinview render, not a source photograph.

Run unit checks with `python -B tests/room_lights.py`,
`node --test tests/runtime.mjs`, and `cargo test --locked --lib room_schedule`.
