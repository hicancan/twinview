# Runtime quality: geometry, tiles, presentation

There are no low/medium/high modes. The policies have separate physical units and do not feed back into one another unintentionally.

- **Geometry error (presentation pixels):** producers must measure the maximum representation error in metres against the same reference, in both directions, with an enclosing 3D tile box. The runtime projects the worst case using the tile's closest view-space depth and lens focal length in pixels. Near-plane crossings refine conservatively; valid zero error stays coarse. Enter refinement above 2 px and leave below or at 1.5 px. The decision uses the presentation viewport, never the adaptive raster dimensions. Missing measurements preserve the previous visible-first detail behavior; do not substitute tile diameter or a value guessed from building type.
- **Residency (bytes):** tile CPU/GPU bytes are the scheduler's hard constraints and are independent of screen-space priority. The untiled eager fallback remains available. A geometry error bound does not guarantee a detailed version can be resident under budget.
- **Frame feedback (ms):** interactive Web, Windows, and Android share one controller. A rolling 12-frame window tracks actual frame-start intervals, with a nominal 16.67 ms budget. A sustained median over budget lowers the internal raster size; recovery requires a faster window and a longer cooldown. Visibility or long inactivity clears the timing window. The presentation, camera, and picking coordinates remain fixed. Offscreen reference rendering is fixed unless the caller explicitly observes interactive frame timings.

The renderer rasterizes depth, lighting, reflections, the scene resolve, and depth-tested overlays at the selected raster size. Its last pass enlarges the premultiplied result into the unchanged presentation surface. At full resolution there is no extra pass or color allocation. The main material/picking/label system continues to use the same camera projection. The native render_target_bytes and Web renderTargetBytes report allocations implied by the active raster dimensions and fixed-size shadows, not opaque swapchain/driver or total process memory.

## Reproduce

    cargo test --locked --lib quality
    node --test tests/quality-runtime.mjs
    cargo run --locked --release --example quality_compare -- PACK_DIR OUT_DIR
    # Optional: replay 33.333 ms intervals into the controller while still
    # measuring actual, completed GPU frame times in both passes.
    cargo run --locked --release --example quality_compare -- PACK_DIR OUT_DIR - 33.333

The native comparison draws the same authored pack, camera, output size, and neutral animation time in fixed and adaptive passes. It outputs each frame time and raster dimensions, nominal attachment bytes, requested scene bytes, two same-camera PNGs, plus RGB MSE on the encoded outputs. Serial offscreen timing includes GPU completion; it is neither display cadence nor an Android/Web frame-rate claim. The stress run tests scale changes, but its controller input is intentionally synthetic. Use the fixed-run record to compare against the previous direct-render path. Web hosts can set adaptiveResolution: false for fixed-raster evidence, and consume per-frame frameIntervalMs, frameBuildMs, renderSize, presentationSize, and renderTargetBytes from onFrame.
