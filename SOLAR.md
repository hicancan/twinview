# Sun, sky and aerial perspective

The manifest's WGS84 `origin_lonlat` (longitude then latitude) selects the
solar calculation location; its local EPSG:32650 XY grid receives exactly the
true-north rotation used by the camera. The Xianlin map datum is
[118.9258421, 32.1157821]. Older packs without an origin keep the previous
[118.93, 32.11] reference and do not acquire an inferred grid rotation.

Use an RFC 3339 timestamp with UTC or an explicit offset where possible. An
offset-free timestamp is Beijing civil time (UTC+08:00), independent of host
timezone. Web and Windows keep their existing time entry points; the Android
UniFFI renderer adds `setTime(iso)` for the same pack-based calculation. Hosts
still own when to set time. The Android API that accepts explicit
altitude/azimuth retains its previous renderer-frame semantics.

The analytic directional sky and sun disk feed the visible background and
reflective materials. The haze now integrates a simple capped density from
camera altitude to surface altitude. Low views retain depth haze; elevated
views see farther while still looking through haze near terrain. The
coefficients are uncalibrated style defaults, not measured visibility,
weather, astronomy-grade refraction or a prediction of foliage/materials.

## Numerical reference

`cargo test --locked solar::tests -- --nocapture` compares east/north/up
vectors against [NASA/JPL Horizons](https://ssd-api.jpl.nasa.gov/doc/horizons.html)
at the older documented reference site, then exercises UTC, Beijing wall
clock, leap-day crossings, missing georeference and UTM grid convergence.
Ephemeris acceptance uses geometric 3D angular separation (<0.06°), rather
than raw azimuth error near the zenith. The algorithm uses
[NOAA's Julian century solar position model](https://gml.noaa.gov/grad/solcalc/calcdetails.html)
without refraction. The independently reproduced Horizons parameters are:

| Parameter | Value |
| --- | --- |
| Target | `COMMAND='10'` (Sun) |
| Observer | `CENTER='coord@399'`, `COORD_TYPE='GEODETIC'`, `SITE_COORD='118.9300,32.1100,0.02'` |
| Output | `EPHEM_TYPE='OBSERVER'`, `QUANTITIES='4'`, `APPARENT='AIRLESS'`, `CSV_FORMAT='YES'` |
| Dates | `TLIST_TYPE='JD'`, `TLIST='2461212.541666667 2461212.666666667 2461213.166666667 2461395.875'` |

## Controlled render comparison

```sh
benchmarks/solar-compare.sh /path/to/base/render /path/to/candidate/render \
  /path/to/pinned-pack benchmarks/round2/gate.json /path/to/results
```

The script uses one pack and one exact camera per rendering, at fixed local
morning, winter twilight and night times. Supply a second authored high camera
in a separate run to assess near/far haze. It records source hashes, PNGs,
scene/draw receipts, 960×540 30-second completed-frame orbit timing and process
peak RSS where GNU time is installed. Compare on the same adapter with the
same renderer features, without concurrent benchmark runs. CPU software
results diagnose correctness and rough regressions only, not target device
gates. No scene assets or extra textures are required by this change; compare
web transfer bytes using matched production wasm builds if making a download
budget claim. These screenshots compare two renderers, not surveyed weather
or aerial visibility.
