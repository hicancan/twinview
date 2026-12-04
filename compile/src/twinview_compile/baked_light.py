"""Bake a local, time-invariant diffuse sky-view texture from authored geometry."""
from __future__ import annotations

import math

import numpy as np
from shapely import intersects_xy

FORMAT = 'twin-ground-sky/1'
MAX_SIDE = 128
TARGET_TEXEL_M = 4.
RADIUS_M = 80.
AZIMUTHS = 16


def bake_ground(bounds, solids, ground):
    """Return a bounded RG8 field in local ENU metres.

    Solids are (authored footprint, absolute roof Z), with no photo content.
    Their column envelope and the compiler's terrain model give the highest
    occluding height in each raster cell. A halo contributes off-field
    occluders; only receiver cells are emitted. This is hemispherical
    diffuse sky visibility, not a time-specific sun or an irradiance survey.
    """
    west, south, east, north = map(float, bounds)
    if not all(map(math.isfinite, (west, south, east, north))) or not (west < east and south < north):
        raise ValueError('baked ground light needs finite nonempty bounds')
    step = max(TARGET_TEXEL_M, max(east - west, north - south) / MAX_SIDE)
    nx = min(MAX_SIDE, math.ceil((east - west) / step))
    ny = min(MAX_SIDE, math.ceil((north - south) / step))
    halo = math.ceil(RADIUS_M / step)
    x = west + (np.arange(-halo, nx + halo) + .5) * step
    y = south + (np.arange(-halo, ny + halo) + .5) * step
    terrain = np.asarray([[ground(i, j) for i in x] for j in y], dtype=np.float64)
    if not np.all(np.isfinite(terrain)):
        raise ValueError('nonfinite terrain grade while baking ground light')
    canopy = terrain.copy()
    for geom, roof in solids:
        if geom.is_empty:
            continue
        if not math.isfinite(roof) or not geom.is_valid:
            raise ValueError('invalid authored occluder while baking ground light')
        x0, y0, x1, y1 = geom.bounds
        a = np.searchsorted(x, x0, side='left')
        b = np.searchsorted(y, y0, side='left')
        c = np.searchsorted(x, x1, side='right')
        d = np.searchsorted(y, y1, side='right')
        if c <= a or d <= b:
            continue
        occupied = intersects_xy(geom, x[None, a:c], y[b:d, None])
        view = canopy[b:d, a:c]
        np.maximum(view, roof, out=view, where=occupied)

    grade = terrain[halo:halo + ny, halo:halo + nx]
    visibility = np.zeros_like(grade)
    # At each azimuth, integrate cos(elevation)*sin(elevation) from
    # the horizon to the zenith, normalizing an unobstructed sky to one.
    for i in range(AZIMUTHS):
        angle = i * math.tau / AZIMUTHS
        dx, dy = math.cos(angle), math.sin(angle)
        samples = {(round(k * dx), round(k * dy)) for k in range(1, halo + 1)}
        horizon = np.zeros_like(grade)
        for ix, iy in sorted(samples - {(0, 0)}):
            distance = math.hypot(ix, iy) * step
            if distance > RADIUS_M:
                continue
            obstacle = canopy[halo + iy:halo + iy + ny, halo + ix:halo + ix + nx]
            np.maximum(horizon, (obstacle - grade - .18) / distance, out=horizon)
        visibility += 1. / (1. + horizon * horizon)
    rg = np.empty((ny, nx, 2), dtype=np.uint8)
    rg[..., 0] = np.rint(visibility * (255. / AZIMUTHS)).astype(np.uint8)
    lo, hi = float(grade.min()), float(grade.max())
    rg[..., 1] = (np.rint((grade - lo) * (255. / (hi - lo))).astype(np.uint8)
                  if hi > lo else 0)
    return {
        'format': FORMAT,
        'size': [nx, ny],
        'bounds_m': [west, south, west + nx * step, south + ny * step],
        'grade_m': [lo, hi],
        'rg8_hex': rg.tobytes().hex(),
    }
