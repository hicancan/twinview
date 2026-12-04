"""Compare the rendered camera plan against independent EPSG:32650 re-projection."""
import argparse
import hashlib
import json
import math
from pathlib import Path

from pyproj import Transformer
from shapely.geometry import LineString, Point, shape
from shapely.ops import transform, unary_union


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for arg in ("map", "route", "poses", "manifest", "out"):
        cli.add_argument(f"--{arg}", required=True, type=Path)
    a = cli.parse_args()
    data = lambda p: json.loads(p.read_text(encoding="utf-8"))
    route, plan, manifest = map(data, (a.route, a.poses, a.manifest))
    layers = a.map/"map"/"layers"
    for name, expected in route["source_sha256"].items():
        got = hashlib.sha256((layers/f"{name}.geojson").read_bytes()).hexdigest()
        if got != expected:
            raise ValueError(f"authored {name} bytes changed")
    transformer = Transformer.from_crs(4326, 32650, always_xy=True)
    x0,y0 = manifest["origin_easting_northing"]

    def xy(lng, lat):
        x,y = transformer.transform(lng,lat)
        return x-x0,y-y0

    source = unary_union([transform(xy, shape(f["geometry"])) for f in data(layers/"ways.geojson")["features"]
                          if f["properties"]["id"] in route["segment_way_ids"]])
    walking = [f for f in plan["frames"] if f["phase"] != "ascent"]
    points = [Point(*f["pose"]["position"][:2]) for f in walking]
    road_errors = [source.distance(p) for p in points]
    agl_errors = [abs(f["pose"]["position"][2] - f["ground_m"] - f["height_agl_m"]) for f in plan["frames"]]
    lnglat = [xy(*p) for p in route["points"]]
    interpolation = LineString(lnglat)
    crossings = []
    for f in data(layers/"buildings.geojson")["features"]:
        outline = transform(xy, shape(f["geometry"]))
        intersect = interpolation.intersection(outline)
        if intersect.length > 0.05:
            crossings.append({"id":f["properties"]["id"],"m_inside_2d_footprint":intersect.length})
    keyframes = {}
    for f in plan["frames"]:
        if f["landmark"]:
            keyframes[f["landmark"]] = f["pose"]
    result = {
        "format":"twinview-axis-route-audit/1",
        "map_revision":route["map_revision"], "walking_samples":len(points),
        "max_camera_horizontal_error_to_authored_centerline_m":max(road_errors),
        "rms_camera_horizontal_error_to_authored_centerline_m":math.sqrt(sum(x*x for x in road_errors)/len(road_errors)),
        "max_numeric_error_in_camera_height_above_packed_terrain_m":max(agl_errors),
        "detected_source_route_2d_footprint_overlaps":crossings,
        "note":"Centerline agreement is not survey accuracy. Overlap flags are 2D, not a collision test; "
               "height error checks the packed scene surface, not field elevation.",
        "keyframes":keyframes,
    }
    a.out.write_text(json.dumps(result,indent=2,ensure_ascii=False)+"\n",encoding="utf-8")
    if max(road_errors)>0.03 or max(agl_errors)>0.002:
        raise SystemExit("axis replay did not reproduce the authored route")


if __name__=="__main__":
    main()
