# WinUI composition host

Build the x64 binding from this directory under a Visual Studio developer shell:

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc
```

Use `twinview_native.dll` with [the C ABI](include/twinview_native.h). Query
`ISwapChainPanelNative` from the existing WinUI panel and call the session
functions on that panel's UI thread. Pass physical backing dimensions and
both composition scales, an initial camera and an offset-bearing ISO time.
On resize the presenter reapplies the inverse
composition transform so interaction remains in logical UI coordinates.
Destroy the session before discarding or replacing its panel.

The DX12 surface uses the same packed scene, material passes and picking
as the other clients. It presents eager geometry before loading a shared
palette and one eligible detail chunk per subsequent frame. The adapter
and frame counters are for load and presentation checks, not screen capture
or GPU benchmarks.

## Continuous-height walking

Configure the existing map camera before calling
`twinview_native_set_walk_world` with the canonical public UTF-8
`entities.json`, `model.json` and Wayfind graph/2 `network.json`. The call
does not retain caller buffers. It is optional for existing map-only hosts,
and ABI 1 entry points and map commands still work without it.

The normal present loop runs the shared walking controller and submits its
single height-dependent camera. Fit operations keep the host's overview
limits. Focused WASD/arrow keys and the standard XInput sticks use the
normalized input stream; Q/E and Page Down/Page Up request an authored
lower/higher floor, not an arbitrary storey jump. Report window and map focus
through the `focus` command so held input is cleared when focus is lost.

The selected walk path can set `followWhenNear` on the `routes` command.
Following starts only near its real origin on matching support and holds
if an authored connection cannot be used. The `frame` query adds nullable
`walk` state, including committed building/level support, feet, eye height,
progress and an available building-relative `floorBaseM`. A host may update
its existing floor presentation when support changes, without fitting or
moving the camera. An unmodeled floor never gains walkable support here.
