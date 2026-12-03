# Continuous-height walking

Walking is an opt-in capability of the shared camera and renderer, not a second
camera or a `setMode` command. Camera zoom changes one clearance over the active
support. At eye height the single rendered view is horizontal by default,
1.6 m above the floor, with a 75° vertical lens. Raising it eases back to the
existing orbit optics. An unsupported focus remains above walking height.
Movement uses a swept disc, acceleration and smoothed look without head bob.
The speed vignette reduces edge RGB by at most 10% and leaves ordinary walking
and the existing map presentation unchanged.

## Browser

Load the matching existing authored entity, indoor and Wayfind graph v2
artifacts; no additional surface, page, control or pack section is needed.
Use the same site revision and vertical datum for all inputs.

```ts
const scene = await attach(canvas, {manifestUrl, packUrl});
const coverage = scene.setWalkWorld({entities, indoor, network});
// Optional start for an existing physical location:
// scene.setWalkWorld({entities, indoor, network, start: {position, building, level}});
scene.onWalk(({support, progress}) => {
  // Consumers may open the matching authored level with their existing setFloor.
  // There is no invented floor or user-interface element in the walking engine.
});
scene.walkTo(destination); // false if not a direct, continuously supported walk
scene.follow(route.path);  // the existing Wayfind path; route solving is not duplicated
```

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
next-turn point. A registered real panel can identify its room when visible;
a point inferred for routing is not a door panel. Unregistered wall hits
retain the canonical building instead of inventing a room pick.

## Native or alternate hosts

Use `WalkWorld::from_artifacts` for the standard artifacts or `WalkWorld::new`
for equivalent authored local metre geometry. Construct `WalkController` with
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
node --test tests/walk-runtime.mjs tests/camera-runtime.mjs tests/input-adapter.mjs tests/runtime.mjs
python build-web.py --variant dual --library-only --out /path/to/sdk
node tests/walk-browser.mjs CHROME /path/to/sdk /path/to/twin /path/to/space /path/to/receipt WebGL2 WebGPU
```

The synthetic fixtures test ramp and step support, wall sliding, water and void
exclusion, room-threshold arrival, stairs, a vertical lift, 75° eye-level optics,
reverse zoom and shared shader validation. The optional authored replay reads
no observation originals. Supply `WALK_ROUTE_JSONL` from the Wayfind guidance
example to record which sampled authored paths physically arrive and which are
held. Software-browser replays exercise the exported adapter and real GPU
pipeline through software rendering; they do not establish phone behavior or
hardware frame rates.

The headless software WebGPU test forces the Vulkan/SwiftShader canvas configuration.
See the [Chromium software canvas issue](https://issues.chromium.org/issues/575926500)
for the instance-loss error with mixed software canvas settings. No launch flag
or compatibility change is applied to the production engine.
