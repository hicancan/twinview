# `twinview` device input

The engine recognizes gestures by device, not by operating system. Rust owns
gesture timing, response curves, snapping, inertia, and stick dead zones. The
browser supplies DOM samples to that same recognizer in WASM; native hosts can
use it directly. This module draws no control and does not move a walking
body, choose a floor, or create another camera.

## One camera, one height

`InputContext.first_person_weight` is a read-only sample from the camera every
frame. Compute it with `first_person_weight_from_height(eye_m, walk_at_m,
map_at_m)`, using elevation **over the active support surface**, not the global
campus datum. The walking camera chooses both ends of the blend, including
indoor supports. The blend is 1 close to the surface, 0 high up, and smooth in
between. There is no public mode setter or separate gesture camera.

Submit logical-pixel samples and **monotonic milliseconds** to
`InputController::push(event, time)`, then call
`frame(InputContext { viewport: [width, height], bearing, first_person_weight },
time)` with the same clock. At native touch down/move, submit all contact
positions for that delivery before draining the frame; keep pointer IDs
stable. `frame.pending` means a recorded sequence has samples dated after
this frame.

- `map` carries `MapAction::Transform` and `Click`. A transform includes zoom,
  turn, tilt and optional before/after screen anchors. On native, call
  `action.apply(&camera_model, &pose, viewport, limits)` for transforms;
  this reuses the terrain ray and optical model in [CAMERA.md](CAMERA.md).
  Clicks have a canvas-local point and the host's optional correlation token.
  `interrupted` cancels in-progress camera motion on new input.
  `active` tracks map drag/quiet wheel/coast; the host can emit moveend when
  it is false after a previously moving frame.
- `walk.move_axis` is a bounded unit-disk request `[right, forward]`;
  `walk.look_degrees` is the one-frame `[turn right, look up]` delta.
  `boost` and `floor_step` are requests, not a physical result. For
  `ground_tap` resolve a walkable support before advancing; a sky,
  retaining wall, lake, or unconnected floor is not a valid destination.
- `joystick` is optional numerical state: screen origin, current point,
  effective stick vector, and height influence. The host can choose whether
  and how to draw it. A deliberate opposing two-finger pinch still emits
  zoom at walking height; thumb movement/look alone does not request altitude.

## Devices

| Device | From high above | Near a support surface |
| --- | --- | --- |
| Mouse | Drag to pan with coast; right/Ctrl drag rotates and tilts; wheel zooms about the pointer; double-click zooms | Hold and drag to look; the host can request optional pointer lock |
| Touch | One-finger pan/coast, two-finger pinch/rotate, north snap, two parallel vertical contacts tilt, double tap or double tap then drag to zoom | Left contact immediately defines a move stick, right contact looks, a tap supplies a destination, deliberate pinch changes altitude |
| Trackpad | Pinch zooms about the pointer, two-finger scroll pans | Pinch or wheel can change altitude |
| Keyboard | Arrows pan, Shift+arrows turn/tilt, plus/minus zoom | WASD/arrows move, Shift boosts, E/Page Up requests the next level, Q/Page Down the previous; repeats do not duplicate a floor action |
| Gamepad | No automatic camera movement | Left stick moves, right stick looks; mapped left-stick press can request boost |
| Gyroscope | Off by default | Explicit opt-in, sensor deltas only; the first reading and orientation reset never swing the camera |

In the browser, `attach(...).input` exposes tuning, numeric events, optional
hardware permissions, and an input-frame subscription. With
`interactive:false` it installs no pointer/keyboard/wheel/gamepad handlers; the
host can still submit samples. An external first-person host supplies the
height signal and consumes walking intent:

```ts
const input = renderer.input;
input.configure({inertiaMs: 180, northSnapDeg: 5});
input.setHeightSource(() =>
  input.weightFromHeight(eyeHeightOverSupport(), walkingThreshold(), mapThreshold())
);
const unsubscribe = input.onInput(({walk, joystick}) => {
  walkingCamera.consume(walk);
  updateOptionalControl(joystick);
});
```

Run pointer lock and gyro enablement only from a host's trusted gesture.
Neither capability is required for input. The browser identifies simulated
trackpad pinch via `wheel.ctrlKey`. Plain `wheel` events do **not** identify
their physical source: auto treats horizontal, fractional, or small pixel
scrolls as trackpad pan. Set `setWheelInterpretation('wheel')` or
`'trackpad'` to disambiguate. This does not alter Ctrl+wheel pinch.

Use the browser Gamepad API's `standard` mapping. On Windows,
`input_xinput::sample(index)` reads XInput slots 0–3 and supplies a zero
sample on disconnect. On Android, use events from `SOURCE_JOYSTICK`,
read `AXIS_X/Y` and `AXIS_Z/RZ` for the supported standard layout, then
forward the sample using `input::screen_sticks([x, y, z, rz], boost)`; for
devices with another mapping, normalize the corresponding four axes in the
adapter. Do not duplicate the response curve or stick dead zones in UI
code. Supply contact coordinates in dp, not framebuffer pixels, and use
MotionEvent uptime consistently for sample and frame. For WinUI, use
DIPs and a single monotonic clock. On focus loss, deactivation, or device
removal reset/zero held input. Every host supplies gyro angles already in
right/up screen convention; browser orientation tracks screen rotation.

## Defaults and evidence

Numbers are explicit, tunable engine defaults, not undocumented values
claimed for another product. The established F1 wheel and pan were retained:
0.002 zoom levels per logical wheel pixel and 180 ms exponential coast.
A 2× pinch span is +1 zoom, two vertical contacts tilt 0.5° per pixel,
and north snap enters within 5° and releases beyond 10°. A second tap
inside 320 ms and 26 px zooms +1; one-finger vertical zoom is 0.009 levels
per px. The default up-to-zoom-in direction follows
[Apple's Maps guide](https://support.apple.com/en-mo/guide/iphone/ipha937272d1/ios);
[Google's Maps guide](https://support.google.com/maps/answer/6396990?co=GENIE.Platform%3DAndroid&hl=en_)
uses the opposite direction. `singleFingerZoomReversed:true` exposes that
choice. Analog/gyro calibration refers to
[Android's controller events](https://developer.android.com/games/sdk/game-controller/controller-input)
and [XInput's stick/dead-zone guidance](https://learn.microsoft.com/en-us/windows/win32/xinput/getting-started-with-xinput).
No claim is made about numeric hand-feel parity on a physical phone.

Run `cargo test --test input -- --nocapture` and
`node --test tests/input-adapter.mjs`. The same timed touch trace
(`tests/input-replay.json`) is exercised natively and in the browser
acceptance for both backend builds:

```sh
python build-web.py --library-only --out <sdk>
node tests/camera-browser.mjs <chrome> <sdk> <terrain-data> <out>
```

The tests assert final camera pose and a negative-elevation terrain anchor,
not just receipt of synthetic events. The native coast replay compares
frame intervals of 15 and 30 ms. Desktop CDP touch injection and
normalized gamepad/gyro samples are not physical touch, gamepad, or
motion-sensor measurements.

The reference replay measured +0.584962501 zoom for a 1.5× span, an outdoor
anchor error of 0.0042 CSS px on the native sloping fixture, and 143.281 ×
42.141 CSS px of coast in 180 ms at both tested frame intervals. Windows
Chrome WebGPU and ANGLE WebGL2 both measured 0.0103 CSS px anchor error on
the compiled campus slope (local Z −15.568 m) and +0.72 zoom for an 80 px
second-tap drag. The Windows XInput import and zero result for an invalid
slot were checked; these are not connected-controller calibration data.
