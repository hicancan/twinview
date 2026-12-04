"""Rebuild the two broad hill-body extents from the public regional height grid."""
import argparse
import collections
import json
import math
from pathlib import Path

import numpy as np
from pyproj import Transformer
from shapely import contains_xy
from shapely.geometry import shape
from shapely.ops import transform

from report import sha256, write_json


def fixture(map_root):
    ref = map_root/"map"
    index = ref/"terrain-region"/"index.json"
    spec = json.loads(index.read_bytes())
    if spec["format"] != "regional-heightfield/1" or spec["vertical_crs"] != "EPSG:3855":
        raise ValueError("expected a projected regional GLO-30 EGM2008 grid")
    heightfield = index.with_name(spec["grid_file"])
    if sha256(heightfield) != spec["sha256"]:
        raise ValueError("regional grid checksum mismatch")
    h = np.fromfile(heightfield,dtype="<i2").reshape(spec["size"])
    if np.any(h == -32768):
        raise ValueError("DEM grid contains voids")
    step = spec["step_m"]
    xx, yy = np.meshgrid(*(origin+np.arange(n)*step
                           for origin,n in zip(spec["origin_xy_m"],h.shape[::-1])))
    to_utm = Transformer.from_crs("EPSG:4326",spec["horizontal_crs"],always_xy=True)
    ox,oy = spec["projected_origin_m"]

    def local(lng,lat):
        x,y = to_utm.transform(lng,lat)
        return x-ox,y-oy

    layers = {n:ref/"layers"/f"{n}.geojson" for n in ("campuses","places","greens")}

    def feature(layer, feature_id):
        selected, = [f["geometry"] for f in json.loads(layers[layer].read_bytes())["features"]
                     if f["properties"]["id"] == feature_id]
        return selected

    def body(name, search):
        peak = h[search].max()
        start = tuple(np.argwhere(search & (h==peak))[0])
        seen = set()
        body = []
        queue = collections.deque([start])
        floor = int(peak)-math.floor(25/spec["unit_m"])
        # The place radius / park polygon registers a summit, not a clipping
        # envelope: grow the connected body on the *unmasked* raster.
        while queue:
            i,j = queue.popleft()
            if (i,j) in seen or not (0<=i<h.shape[0] and 0<=j<h.shape[1]):
                continue
            seen.add((i,j))
            if h[i,j] < floor:
                continue
            body.append((i,j))
            queue.extend(((i-1,j),(i+1,j),(i,j-1),(i,j+1)))
        ids = tuple(zip(*body))
        x,y = xx[ids],yy[ids]
        pad = step/2
        return {"name":name,"bounds_m":[float(x.min()-pad),float(y.min()-pad),
                                      float(x.max()+pad),float(y.max()+pad)],
                "source_peak_xy_m":[int(xx[start]),int(yy[start])],
                "source_peak_orthometric_m":round(float(peak)*spec["unit_m"],5),
                "source_connected_samples":len(body)}

    dx,dy = local(*feature("places","周边/丁山")["coordinates"])
    yang = transform(local,shape(feature("greens","仙林/greens/267")))
    campus = transform(local,shape(feature("campuses","仙林")))
    return {
        "format":"twinview-regional-overview/1",
        "origin_easting_northing":[ox,oy],
        "campus_bounds_m":[round(v,2) for v in campus.bounds],
        "source":{
            "data_repo":"https://github.com/hicancan/njupt-map",
            "terrain_sidecar":"map/terrain-region/index.json",
            "terrain_sidecar_sha256":sha256(index),
            "regional_grid_sha256":spec["sha256"],"regional_grid_step_m":step,
            "authored_layer_sha256":{n:sha256(p) for n,p in layers.items()},
            "regional_dsm":spec["source"],
            "footprint_definition":"Unclipped 4-connected component within 25 m of each measured "
                                   "summit, expanded by half a grid cell to cover hill shoulders. "
                                   "Summit search: 300 m radius of 周边/丁山; 羊山 uses the authored "
                                   "park polygon 仙林/greens/267. A natural hill does not have a cadastral boundary.",
        },
        "footprints":[body("丁山",(xx-dx)**2+(yy-dy)**2<=300**2),
                      body("羊山",contains_xy(yang,xx,yy))],
    }


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--map",required=True,type=Path)
    choice = cli.add_mutually_exclusive_group(required=True)
    choice.add_argument("--out",type=Path)
    choice.add_argument("--check",type=Path)
    a = cli.parse_args()
    computed = fixture(a.map)
    if a.out:
        write_json(a.out,computed)
    elif json.loads(a.check.read_text(encoding="utf-8")) != computed:
        raise SystemExit("the checked fixture does not match the frozen source grid")
