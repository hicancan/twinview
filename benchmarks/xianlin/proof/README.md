# Xianlin streets and light: original comparison evidence

These archived measurements predate rebasing onto the camera and streaming engine.
Do not use their timings as measurements of the rebased branch. The merge
candidate excludes the proposed street-furniture pipeline and its assets;
it keeps the pinned map’s pre-existing fixtures unchanged.

The original comparison used Twinview baseline `c86ca37d459a2284a80490164445e8faca81e0b4` and
runtime `3eed54e8b6748c0dd7dff871f324b9514767c4ce` using map revision
`8b750586f836b19cb1b693770b3b9b294c3e9f6c`. The later documentation and
ground-camera example do not change this runtime or compiled pack.

![Matched Twinview renders before and after](matched-camera-preview.webp)

The preview is downsampled. The fixed-view receipt hashes the original
1920×1080 renders. Gate, library, shore, and registered aerial use the
same cameras, times, and Linux Vulkan llvmpipe backend on both sides.
The aerial pose demonstrates composition but crops part of the distant
horizon, and is not a mountain-height control. The mid-spine camera is
1.65 m above the packed ground at the midpoint of authored pedestrian
way `仙林/way/0469` (鼎新大道), looking toward `仙林/way/0470`; the packed
ground there is −14.8962 m in both versions. This is a fixed diagnostic
view, not evidence of continuous walking or a GPS survey.

| Scope | Independently verified evidence | Not claimed |
| --- | --- | --- |
| Vegetation | 2,454 existing foliage anchors retained, 1,126 additional OSM woodland-derived shared-palette crowns; all actual serialized new anchors in their source polygons. | Individual row/tree positions, species, survey error. |
| Sun and sky | Eight JPL/PROJ cases, max angular residual 0.00716°; exact matched fixed renders, unchanged contrast and late-night luma gates. | Measured weather, matched exposure, aerial silhouette survey. |
| Ground bake | 18,432 B RG8 opt-in bake; same runtime/geometry, 135,455 changed daytime pixels, exactly zero night difference; direct shadows still track time. | Device budget or static baked sunlight. |
| Window schedule | Archived published v5 matched pane attribution and on/off control: 219 rooms joined, 42,735 B portable intervals, selected lit pane contrast 19.30:1 with adjacent pane unchanged. See [window evidence](../../../ROOM-LIGHTS.md). | Actual occupancy, same-match on all candidate/host deployments. |
| Terrain | 237 water and 316 shore vertices in tolerance, 0 m² dry overlap, 117 stable building bases; independent geographic audit unchanged. | New fine-scale survey or completing the walking route. |

Candidate manifest, pack and input SHA values are in `rebuild-receipt.json`.
Two isolated compiles produced byte-identical manifest and pack. Eager pack
data remains 377,199 B; plain manifest plus eager changes 522,790→560,266 B
(+7.17%), and range-addressed pack changes 4,109,054→4,129,731 B (+0.503%).
These are serialized scene bytes, not a measured HTTP connection.

One isolated 30-second orbit per arm at 480×270 on Linux Vulkan llvmpipe
(two CPU cores, `LP_NUM_THREADS=2`) completed 58 frames each. Mean frame
time was 523.05→521.69 ms; P95 742.60→787.24 ms (+6.0%); peak RSS
945,192→948,896 KiB; mean draws 322.83→336.34. Treat this as a software
diagnostic, not as a +6% production regression estimate or a budget pass.
For reproducible captures, use [the paired runner](../capture_pair.py)
with both binaries, exact packs and the same camera profile/backend.

Compiler tests, Node/Python room-light tests, native Rust tests, six real
pack fixtures, and WASM, Android aarch64, Windows x86_64 toolchain checks
pass. These are not installed-client tests. The independent review does
**not** sign release readiness: real three-client timing/memory/download
and route acceptance, real street-tree survey, and furniture locations +
GPU instancing remain open. The branch does not enable these options in
the StuDev host or change a production data pointer.

## Attribution

Scene composition: hicancan / njupt-map, CC BY 4.0 where applicable.
Spatial data: © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright),
[ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/). Elevation:
Copernicus GLO-30; see the pinned map's
[terrain provenance](https://github.com/hicancan/njupt-map/blob/8b750586f836b19cb1b693770b3b9b294c3e9f6c/bindings/terrain/README.md)
and [license inventory](https://github.com/hicancan/njupt-map/blob/8b750586f836b19cb1b693770b3b9b294c3e9f6c/LICENSES.md).
The paired images are renderer output only, not source photos or video
frames. Source appearances and school marks have separate rights.
