# Release packages

Run **Build and verify Twinview release** manually to rehearse a build. A manual run only stores an Actions artifact named `verified-release`; it never creates a tag, release or deployment. To publish, a maintainer pushes an existing version-matched `vX.Y.Z` tag. After all three builds and artifact checks pass, the workflow creates one GitHub release. Existing assets are never overwritten. No npm registry publish is needed.

| Download for 0.1.1 | Contents and use |
| --- | --- |
| `twinview-0.1.1.tgz` | Install with npm. Includes the JS API, type declarations, WebGPU-first loader, both binary variants and their matching JS glue. |
| `twinview-webgpu-only-0.1.1.wasm`, `twinview-dual-0.1.1.wasm` | Individually downloadable copies of the exact WASM binaries in the tgz. Use their matching JS glue from that same tgz. |
| `twinview-windows-x64-0.1.1.zip` | x64 WinUI host DLL, C header and MSVC import library. |
| `twinview-android-0.1.1.zip` | Embedded SurfaceView shared libraries (arm64-v8a and x86_64), generated Kotlin bindings and surface bridge. |
| `release.json`, `SHA256SUMS` | Source commit, byte counts and digests. Download the whole set and run `sha256sum -c SHA256SUMS`. The unpacked packages carry the same `REVISION`. |

Web consumers pin the **published** `twinview-0.1.1.tgz` and its npm lockfile integrity. Native consumers can use the release artifacts or build against the full renderer commit recorded in `release.json`. Scene assets and application binaries are distributed separately.
