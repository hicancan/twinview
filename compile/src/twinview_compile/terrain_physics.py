"""The authored source of ordinary ground, before road/entry physical overrides.

Independent of material names, visual meshes, camera LoD, normal/UV packing,
feature drawing order, or whichever detail blocks happen to be resident.
Coordinates are scene XY metres and +Z above the single local vertical datum.
"""
from __future__ import annotations

from math import isfinite
from shapely import get_parts, prepare, union_all
from shapely.geometry import Polygon


def _polygons(geom):
    if geom is None or geom.is_empty:
        return
    if geom.geom_type == "Polygon":
        if geom.area > 0:
            yield geom
    elif geom.geom_type in ("MultiPolygon", "GeometryCollection"):
        for child in get_parts(geom):
            yield from _polygons(child)


def _wet(terrain, surfaces, domain, authored_water):
    # Never infer a disc from a registered point or a boundary from a material.
    # A claim whose water level is unresolved is still positively non-walkable.
    records = list(getattr(terrain, "waters", ()))
    for entry in surfaces or ():
        records.append(entry[0] if isinstance(entry, (tuple, list)) else entry)
    geoms = [part for w in records for part in _polygons(w.polygon)]
    # Display contours may simplify a real cove or island. Keep the original
    # author polygons as positive non-walkable evidence too; never infer a
    # body from its bbox, point, or exterior ring alone. Existing independent
    # wet claims (including unresolved areas) remain conservative constraints.
    for polygon in authored_water:
        geoms.extend(_polygons(polygon))
    partition = getattr(getattr(terrain, "region", None), "water", None)
    if partition is not None:
        for shape in (partition.wet, partition.uncertain):
            geoms.extend(_polygons(shape))
    return union_all(list(_polygons(union_all(geoms).intersection(domain))))


def terrain_support(terrain, area, water_surfaces, *, authored_flat=None, authored_water=()):
    """Return (support envelope, grade facets, forbidden wet mask).

    Each facet is (Polygon, (origin_x, origin_y, origin_z, dz_dx, dz_dy)).
    Use z=origin_z+(x-origin_x)*dz_dx+(y-origin_y)*dz_dy. The envelope
    is before water subtraction; water, including mutually inconsistent level
    claims, must always be removed from ordinary support. Interior holes are
    not broadened to their exterior ring. authored_water carries unsimplified
    local-XY polygon geometries, not rendered meshes. No plane is extrapolated.

    area is the site's prepared near extent, not itself a source of height.
    Only a separately supplied, explicitly authored flat polygon can give an
    inactive terrain a zero-height surface. For a regional source the actual
    sparse terrain.domain, not a rectangle or the near render clip, controls.
    """
    empty=Polygon()
    if terrain is None or not terrain.active:
        if authored_flat is None:
            return empty, iter(()), empty
        domain=union_all(list(_polygons(area.intersection(authored_flat))))
        wet=_wet(terrain,water_surfaces,domain,authored_water)
        return domain, ((p,(0.,0.,0.,0.,0.)) for p in _polygons(domain)), wet

    regional=getattr(terrain,"region",None) is not None
    domain=terrain.domain if regional else union_all(list(_polygons(terrain.domain.intersection(area))))
    if domain.is_empty:
        return empty, iter(()), empty
    if domain.geom_type not in ("Polygon","MultiPolygon") or not domain.is_valid:
        raise ValueError("terrain support requires a valid authored polygonal domain")
    prepare(domain)
    wet=_wet(terrain,water_surfaces,domain,authored_water)

    def facets():
        # Read physical grade facets *after* registered grade and shoreline
        # operations. region.faces can describe a saved visual subset and is
        # deliberately not a source of support, even when it is available.
        sources=terrain.facets if regional else terrain.facets_on(domain)
        for f in sources:
            plane=(*f.anchor,f.east_slope,f.north_slope)
            if len(plane)!=5 or not all(isfinite(a) for a in plane):
                raise ValueError("non-finite physical grade plane")
            for p in _polygons(f.polygon if domain.covers(f.polygon)
                               else f.polygon.intersection(domain)):
                yield p,plane
    return domain,facets(),wet
