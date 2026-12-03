# Scene overlays

The app keeps its own route selection, floor animations, room labels, and HTML
location marker. The renderer accepts the existing WGS84 route line arrays and
`model.json` Polygon/MultiPolygon geometry. No pack or indoor data format adds
an overlay section.

- `setRoutes(routes, chosen, style?)` replaces the scene routes; `([], 0)`
  clears them. Route width is in logical pixels at zoom 14 and 18 (with
  interpolation). The defaults are the existing day/night stroke, casing, and
  alternate colors and widths. Solar altitude selects the palette using the
  existing 0.55 twilight cutoff. Native callers can supply zoom and framebuffer
  pixels per logical pixel via `set_route_view`.
  Legacy `[lng, lat]` points and level-zero points drape outdoors. A point
  `{position:[lng, lat], level, heightM, building?}` with a nonzero level uses
  its authored campus-local walking elevation (top of the walking surface, not
  height above the floor or an ellipsoidal elevation). A vertical segment at identical
  XY is valid for a lift; stairs and mixed entry segments join the actual
  supplied graph positions, without guessing connector geometry. The wayfind
  `route.path` may be passed directly. Drive the active cut by passing that
  point's building/level from the model to
  `setFloor` on the caller's navigation progress event; clear it outdoors.
- `setFloor({building, level, plate, rooms, cores, shell?, heightM?, levels?,
  modelColor?, slabColor?, coreColor?})` takes the one-based level, room IDs and
  colors, and typed cores. The optional footprint, height, storey count, and
  colors come directly from the caller's existing model and palette. Pass null
  to close the floor. The selected original shell is masked while the slice is
  visible, independently of any explicit `setHidden`.
- `setFloorView(lift, lid, baseM?)` changes only presentation, without replacing
  geometry. Lift 0–1 moves the part above the selection by 0–22 m. Lid opacity
  up to 0.01 hides it. Optional base metres interpolate floors relative to the
  common canonical building base. Surroundings keep their independent
  `setFlatten`/`setFade` animation. `buildingBaseHeight(id)` and
  `floorRoomHeight()` report absolute height in the campus metre datum, for
  caller-projected labels. The renderer does not create an HTML location marker.
- `pick` returns the frontmost visible building and room, including room IDs
  that exist in the caller's model but not in the pack's façade binding table.
  It does not pick route strokes. The native merged picker uses normalized
  top-left x/y; the browser API accepts logical canvas pixels.

The shared Rust overlay takes the same shapes on desktop, Android, WebGPU and
WebGL 2. Route centerlines split where the actual dry eager grade or a streamed
road/deck surface changes; the fragment stroke uses those same faces as
its carrier, rather than floating on a constant plane. Newly arrived
walkable tiles recalculate the route only when they overlap its carrier
bounds. Water is never a substitute for a not-yet-streamed bridge and
unsupported ground is not extrapolated. Route paint tests existing hardware depth without writing to it.
The floor's solid parts and visible lid test and write the same depth. A fading
lid blends only its nearest surface and still occludes room picks until hidden.
Room and plate holes remain cut through their caps; the old per-ring 97% room
inset preserves visual separation between adjoining rooms.

Run the Rust tests with `cargo test --locked --lib`. For pixel and pick
assertions on both browser backends, first build the dual library and run
`node tests/overlays-browser.mjs CHROME SDK_PATH RESULT_PATH [CAMPUS_PACK_PATH]`.
With no pack path it runs the synthetic depth and palette regressions. Passing the
terrain pack additionally checks the authored Teaching 4 room/courtyard and
captures the real lake bridge route. The synthetic case also checks the
depth of an indoor lift segment before and after opening the active floor. The fixture records its source revision.
