# Continuous-height walking

Walking is an opt-in capability of the shared camera and renderer, not a second
camera or a `setMode` command. Camera zoom changes one clearance over the active
support. At eye height the single rendered view is horizontal by default,
1.6 m above the body's physical support, with a 75° vertical lens. This is
not the height of a separate orbit/visual terrain sample. `eyeOverSupportM`
is measured from `footM` when a stance exists. Raising the camera eases back
to the existing orbit optics. An unsupported focus remains above walking height.
Movement uses a swept disc, acceleration and smoothed look without head bob.
The speed vignette reduces edge RGB by at most 10% and leaves ordinary walking
and the existing map presentation unchanged.

## Browser

Use the same published campus generation as the scene manifest and pack.
Pass `entities.json`, `model.json`, and `network.json` directly, as decoded
objects or JSON text. No second entities file, authoring `indoor.json`,
additional pack section, or page is required.

```ts
const scene = await attach(canvas, {manifestUrl, packUrl});
const coverage = scene.setWalkWorld({entities, model, network});
// Optional start for an existing physical location:
// scene.setWalkWorld({entities, model, network, start: {position, building, level}});
scene.onWalk(({support, progress}) => {
  // Consumers may open the matching authored level with their existing setFloor.
  // There is no invented floor or user-interface element in the walking engine.
});
scene.walkTo(destination); // false if not a direct, continuously supported walk
scene.follow(route.path);  // existing Wayfind path from the current physical foot
```

For a world traversal with authored spawn data, configure
`settings: {airNavigation: true}` and call
`scene.spawnAt({position: gateLngLat, level: 0})`. It sets the *same* camera
and physical foot to eye height on a verified dry stance. A failed stance returns
`false` and does not relocate. Coordinates belong to the authored world; the
kernel does not special-case a campus. To spawn on the eager first frame, pass
`walkWorld` and `spawn` to `attach`. Without an explicit level, spawn
targets outdoors (unlike `walkTo`, which defaults to current support).

Use `scene.flyTo({center: libraryLngLat, heightAboveGroundM: 500, pitch: 0})`
to fly to a measured height above the current packed ground at that center.
WASD or a controller's movement is scaled continuously with height, from 1.5 m/s at eye
height to approximately 45.6 m/s at 500 m in the default tuning. Ground
movement remains swept against walls, voids and non-walkable terrain; at
map height the airborne camera can move across covered terrain and its
lens stays above the packed surface. This models terrain, not airborne
collision against volumetric roofs or foliage. Map gestures and the older
opt-in walking inputs retain their existing behavior with the setting off.

Pack-based walking requires a `heightfield-walk/1` ground declaration.
Outdoor support is fixed when the eager pack loads: changing a paving colour,
loading a painted road detail, or evicting a visible tile does not change
where a walker can stand. Actual steps, ramps and other authored level
changes remain physical. Older packs can still render, but do not initialize
walking from their visible surfaces.

The publication fields used by walking are:

- `entities.json`: the normal public array. Exact `id` values are not rewritten.
  `kind` identifies campus/building/floor/room; `parent` registers a floor to its
  building and a room to its floor. For a floor, `levels` is its signed integer
  storey ordinal, not the building's storey count. Level zero means outdoors.
- `model.json`: `buildings[].{id,geometry}` provides campus obstacles.
  `floors[floorId]` contains the matching `level`, `plate`,
  `cores[].{kind,geometry}`, and `rooms[].{id,geometry}`. These are closed
  GeoJSON Polygon or MultiPolygon rings in WGS84 **[longitude, latitude]**
  degrees. Context shells are visual only for this contract.
- `network.json`: Wayfind `wayfind-graph/2`. A node is
  `[lng, lat, level, heightM, building?]`; nonzero levels identify the same
  building/floor and carry metres relative to the campus scene datum, not
  metres above terrain. A route connection comes from the graph's typed,
  walk-enabled edges and still needs physical support at both ends. A modeled
  floor without any graph nodes is not a walking floor; a graph floor
  missing its model geometry is rejected. Invalid IDs, inconsistent levels
  or heights, and missing room geometry cannot open walking support.

To reposition and follow as one explicit user action, use this instead of
calling `follow` from a camera `moveend` callback:

```ts
const stance = await scene.startFollowing(route.path, {
  zoom: 24, pitch: 85, bearing: scene.getBearing(), duration: 1400,
}, style);
```

Choose a near-ground zoom/pitch for your viewport and camera limits. The
existing route sets the required starting layer. An exact standable origin
wins; for an obstructed contact, the engine looks for the first valid
position on the original same-layer segment within 0.36 m at default
settings. An immediate typed door, stair, or lift may use its verified
entry stance. The search uses the ordinary body clearance and grade, does
not cross a wall or choose another layer, and never modifies the guide.

Camera samples during the ease are previews, not physical steps. The engine
checks the destination again before committing the foot and starting the path.
The result reports requested and chosen WGS84 positions, scene-datum height,
support and `offsetM`. Unsupported or canceled starts resolve to `null`;
this also covers a passage already in progress. Invalid input rejects the
promise. A successful landing is not an arrival: the existing `onWalk`
state still reports later obstacles and arrival. Ordinary `follow` never
relocates, and `stopWalking()` also cancels a pending explicit start.

Walk on supported scenes only. A direct target defaults to the active surface;
to name another storey explicitly, supply both its canonical building and
integer level. `walkTo` cannot cross to another surface by guessing. Use the
existing Wayfind route for cross-storey navigation. `getWalkState()` is the last
presented walking state; `onWalk` is a frame subscription (returns a cleanup
function), suitable for reacting to floor transitions without adding a screen.
`stopWalking()` stops guidance; a passage already underway finishes at its
validated end. `setWalkWorld(null)` releases walking data and restores ordinary
input/presentation. No walking assets are requested on the ordinary first frame.

The known outdoor buildings block movement. Dry packed support is sampled
directly, not synthesized from a line; unloaded decks, lakes, unsupported
slopes and gaps stay blocked. Indoor support uses the authored plate less rooms,
cores and holes. Crossings require corresponding typed graph passages with
real threshold/core support. Lifts travel vertically through the agreed
core; no automatic lift enters away from the correct landing. Movement
does not widen narrow routes or override collision when a routing skeleton
does not represent adequate physical clearance. It reports `blocked` instead.
This is model navigation, not a measured accessibility or evacuation guide.

The existing selected route paint draws the guidance line and a depth-tested
next-turn point. An existing optional `doors` input can register a real panel:
`{floor:{building,level},room,ends:[[x0,y0],[x1,y1]],heightM}`. The endpoints
are campus-local XY metres and the height is above that floor. This is for
independently registered panels only; no panel is required from the three JSON
files and a point inferred for routing is not a door panel. Unregistered wall hits
retain the canonical building instead of inventing a room pick.

## Native or alternate hosts

Use `WalkWorld::from_artifacts(scene, entities, model, network)` for the same
public JSON strings, or `WalkWorld::new` for independently registered local
metre geometry in a native host. Construct `WalkController` with
`WalkSettings`. Sample `input_context` before draining H2. Submit one
`InputFrame` per update and pass its actual elapsed seconds to `input`.
Movement axes and per-frame look deltas are already blended by H2. Carry the
returned `pose` into the next frame and draw the returned `camera`; do not use
a second orbit or call a cancelling camera setter every frame.

Set the guidance overlay on a new route using `Renderer::set_walk_guide`; update
vignette and turn with `set_walk_presentation(Some(&frame))`. Pass `None` when
the host releases the capability. On a streamed change, use
`WalkWorld::refresh_support` so real decks become available with their meshes.
Use `pick_walk_entity` with the last presented `WalkFrame`; normalized coordinates
match the ordinary native pick contract. Hosts still own which known F2 floor
model to display. Nothing in the shared kernel draws a joystick or app control.

## Replays

```sh
cargo test --locked --test walk
WALK_TWIN_DIR=/path/to/twin WALK_SPACE_DIR=/path/to/space \
  cargo test --locked --test walk compiled_artifacts -- --ignored --nocapture
node --test tests/walk-runtime.mjs tests/camera-runtime.mjs tests/input-adapter.mjs tests/runtime.mjs tests/walk-start-runtime.mjs
python build-web.py --variant dual --library-only --out /path/to/sdk
node tests/walk-browser.mjs CHROME /path/to/sdk /path/to/twin /path/to/space /path/to/receipt WebGL2 WebGPU
```

The map authoring output and the walking SDK's published schema are not
interchangeable. Rebuild an isolated replay fixture from the **same pinned**
source as the pack (no production publication or extra assets):

```sh
python tests/camera-walk-fixture.py MAP_CHECKOUT MAP_CHECKOUT/build/space/仙林 SPACE
WALK_TWIN_DIR=TWIN WALK_SPACE_DIR=SPACE CAMERA_RECEIPT_DIR=RECEIPTS \
  cargo test --locked --test camera-world -- --ignored --nocapture
CAMERA_AXIS_REPLAY=1 node tests/walk-browser.mjs CHROME SDK TWIN SPACE RECEIPTS WebGL2
```

The native replay checks the actual gate stance, shared camera clearances,
and the terminal library 500 m pose; it can save the two renderer camera
JSON files. The browser check captures the two fixed views through the
public entry point. Neither implies that every scene waypoint is physically
connected. To test that separately, give the native replay
`WALK_AXIS_ROUTE_JSON` from the axis benchmark route generator. This
enables a collision-driven walk and reports the exact first blocker
instead of silently replaying poses beyond it.

The synthetic fixtures test ramp and step support, wall sliding, water and void
exclusion, room-threshold arrival, stairs, a vertical lift, 75° eye-level optics,
reverse zoom and shared shader validation. The optional campus replay uses the derived published files
`entities.json`, `model.json`, and `network.json`, with no observation originals. Supply `WALK_ROUTE_JSONL` from the Wayfind guidance
example to record which sampled authored paths physically arrive and which are
held. Software-browser replays exercise the exported adapter and real GPU
pipeline through software rendering; they do not establish phone behavior or
hardware frame rates.

The headless software WebGPU test forces the Vulkan/SwiftShader canvas configuration.
See the [Chromium software canvas issue](https://issues.chromium.org/issues/575926500)
for the instance-loss error with mixed software canvas settings. No launch flag
or compatibility change is applied to the production engine.

### Optional compiled openings

One author door registry can be carried in the existing scene manifest; no
fourth walking artifact is uploaded by the host. `setWalkWorld({entities,
model, network})` still takes the published identities, model, and Wayfind
graph/2. A scene without this registry keeps the old geometry and behavior.

`manifest.doors` has the format `twinview-doors/1`, existing scene material
indices `materials.frame` and `materials.leaf`, and an `apertures` array.
Each entry identifies a `building`, stable `floor`, signed `level`, and
exactly one `room` or `entrance`. `anchor` is the unmoved authored
[longitude, latitude] graph contact; `span` is the clear plan opening in
local metres, with the owning side to its left. `base_m` is in the scene's
vertical datum and `height_m` is measured upward from it. An inferred
entrance can include wall-normal `reveal_m` bounds, the actual local shell
setback and both derived jamb depths. They are bounded render geometry,
not an observed doorway or permission to insert new ground or graph edges.
`inferred`, `closed`, `leaves`, and the optional selected hinge describe
components in this same opening. Unknown, unbound, or closed openings never
grant a walking passage.

The compiler checks ownership and physical wall support. The walking core
additionally checks the published same-floor typed room contact or exterior
graph transition, the full body, the surrounding walls and fitted floor or
dry apron. An inferred visual opening can remain physically unavailable
if the graph, landing, or vertical step is unsuitable. Frame, leaf and
remaining room-wall collision apply to standing, normal sweeps, and stair
exit checks; an opening never removes the rest of a room wall from
collision. Floor overlays, native passes and browser passes consume the
same descriptors. Applications that have not updated the kernel can
decode the same pack format but do not gain its new walking behavior.
