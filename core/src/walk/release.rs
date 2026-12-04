//! Decode one campus publication; the authoring entities and indoor export are
//! not alternate runtime shapes.
use super::{geometry::Polygon, world::DoorGeometry};
use super::{
    FloorKey, PassageKind, WalkConnection, WalkCore, WalkFloor, WalkPolygon, WalkSite, WalkSurface,
    WalkTarget,
};
use crate::{
    camera::CameraModel,
    doors::{DoorAperture, DoorRegistry, REFERENCE_TOLERANCE_M},
    overlay::FloorGeometry,
};
use anyhow::{ensure, Context, Result};
use glam::DVec2;
use serde::{de, Deserialize, Deserializer};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;
const MAX_WORLD_ITEMS: usize = 1_000_000;

#[derive(Deserialize)]
struct Entity {
    id: String,
    kind: String,
    parent: Option<String>,
    levels: Option<i32>,
}

#[derive(Deserialize)]
struct CampusModel {
    campus: Option<String>,
    buildings: Vec<IdentifiedGeometry>,
    #[serde(deserialize_with = "floor_rows")]
    floors: BTreeMap<String, Floor>,
}

#[derive(Deserialize)]
struct IdentifiedGeometry {
    id: String,
    geometry: FloorGeometry,
}

#[derive(Deserialize)]
struct Floor {
    level: i32,
    plate: FloorGeometry,
    cores: Vec<Core>,
    rooms: Vec<IdentifiedGeometry>,
}

#[derive(Deserialize)]
struct Core {
    kind: String,
    geometry: FloorGeometry,
}

fn floor_rows<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Floor>, D::Error> {
    struct UniqueFloors;
    impl<'de> de::Visitor<'de> for UniqueFloors {
        type Value = BTreeMap<String, Floor>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("public model.floors with unique entity IDs")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut floors = BTreeMap::new();
            while let Some((id, row)) = map.next_entry::<String, Floor>()? {
                if floors.insert(id, row).is_some() {
                    return Err(de::Error::custom("duplicate public model floor ID"));
                }
            }
            Ok(floors)
        }
    }
    deserializer.deserialize_map(UniqueFloors)
}

#[derive(Deserialize)]
struct Graph {
    format: String,
    nodes: Vec<Node>,
    edges: Vec<(usize, usize, f64, u32, i32, PassageKind)>,
    flags: Flags,
    #[serde(default)]
    targets: BTreeMap<String, Vec<usize>>,
}

#[derive(Deserialize)]
struct Flags {
    walk: u32,
}

#[derive(Deserialize)]
struct Node(f64, f64, i32, f64, #[serde(default)] Option<String>);

struct PhysicalFloor {
    plate: Vec<WalkPolygon>,
    cores: Vec<WalkCore>,
    rooms: Vec<(String, Vec<WalkPolygon>)>,
}

/// An opened room is still bounded by every original wall except exact
/// registered spans. Retain an ordinary solid if the model disagrees.
fn room_walls(shapes: &[WalkPolygon], doors: &[&DoorAperture]) -> Result<Option<Vec<[DVec2; 2]>>> {
    let mut matched = vec![0; doors.len()];
    let mut result = Vec::new();
    for shape in shapes {
        let polygon = Polygon::new(shape.clone())?;
        for ring in &shape.0 {
            for points in ring.windows(2) {
                let (a, b) = (DVec2::from_array(points[0]), DVec2::from_array(points[1]));
                let length = a.distance(b);
                if length < 1e-8 {
                    continue;
                }
                let along = (b - a) / length;
                let mut cuts = Vec::new();
                for (i, d) in doors.iter().enumerate() {
                    let Some([lo, hi]) = d.cut_on(a, b) else {
                        continue;
                    };
                    let [p, q] = d.ends();
                    let inward = (q - p).normalize().perp() * 0.002;
                    let center = a + along * ((lo + hi) * 0.5);
                    if !polygon.contains(center + inward) || polygon.contains(center - inward) {
                        return Ok(None);
                    }
                    cuts.push([lo, hi]);
                    matched[i] += 1;
                }
                cuts.sort_by(|a, b| a[0].total_cmp(&b[0]));
                let mut t = 0.;
                for [lo, hi] in cuts {
                    if lo - t < 1e-7 {
                        return Ok(None);
                    }
                    result.push([a + along * t, a + along * lo]);
                    t = hi;
                }
                result.push([a + along * t, b]);
            }
        }
    }
    Ok(matched.into_iter().all(|n| n == 1).then_some(result))
}

pub(super) fn walk_site(
    projection: &CameraModel<'_>,
    entities: &str,
    model: &str,
    network: &str,
    registry: Option<&DoorRegistry>,
) -> Result<(WalkSite, DoorGeometry)> {
    ensure!(
        entities
            .len()
            .saturating_add(model.len())
            .saturating_add(network.len())
            <= MAX_SOURCE_BYTES,
        "public walking source byte budget exceeded"
    );
    let entities: Vec<Entity> =
        serde_json::from_str(entities).context("invalid public entities.json")?;
    let model: CampusModel = serde_json::from_str(model).context("invalid public model.json")?;
    let Graph {
        format,
        nodes,
        edges,
        flags,
        targets,
    } = serde_json::from_str(network).context("invalid public network.json")?;
    ensure!(
        format == "wayfind-graph/2" && flags.walk == 1,
        "walking requires Wayfind graph/2 with its canonical walk flag"
    );
    ensure!(
        nodes.len() + edges.len() + entities.len() + targets.len() <= MAX_WORLD_ITEMS,
        "public walking source item budget exceeded"
    );

    let polys = |g: FloorGeometry| -> Result<Vec<WalkPolygon>> {
        let parts = match g {
            FloorGeometry::Polygon(x) => vec![x],
            FloorGeometry::MultiPolygon(x) => x,
        };
        ensure!(!parts.is_empty(), "missing public walking geometry");
        parts
            .into_iter()
            .map(|poly| {
                ensure!(!poly.is_empty(), "missing public walking geometry rings");
                poly.into_iter()
                    .map(|ring| {
                        ensure!(
                            ring.len() >= 4 && ring.first() == ring.last(),
                            "public walking geometry needs closed WGS84 rings"
                        );
                        ring.into_iter()
                            .map(|point| {
                                projection
                                    .local_xy(point)
                                    .context("invalid public walking longitude/latitude")
                            })
                            .collect::<Result<Vec<_>>>()
                    })
                    .collect::<Result<Vec<_>>>()
                    .map(WalkPolygon)
            })
            .collect()
    };

    let mut identity = BTreeMap::new();
    for e in &entities {
        ensure!(
            !e.id.is_empty() && identity.insert(e.id.as_str(), e).is_none(),
            "missing or duplicate public entity ID: {}",
            e.id
        );
    }
    let entity = |id: &str, kind: &str| -> Result<&Entity> {
        let row = identity
            .get(id)
            .copied()
            .with_context(|| format!("unknown public entity ID: {id}"))?;
        ensure!(
            row.kind == kind,
            "wrong public entity kind for {id}: expected {kind}"
        );
        Ok(row)
    };
    ensure!(
        entities.iter().any(|row| row.kind == "campus"),
        "missing public campus entity"
    );
    if let Some(campus) = &model.campus {
        entity(campus, "campus")?;
    }

    let mut building_shapes = BTreeMap::new();
    for building in model.buildings {
        entity(&building.id, "building")?;
        ensure!(
            building_shapes
                .insert(building.id, building.geometry)
                .is_none(),
            "duplicate public model building ID"
        );
    }
    let mut site = WalkSite::default();
    let mut wall_ranges = BTreeMap::new();
    let mut floor_by_id = BTreeMap::new();
    let mut floor_keys = BTreeSet::new();
    let mut rooms_by_floor = BTreeMap::<&str, BTreeSet<&str>>::new();
    for e in &entities {
        match e.kind.as_str() {
            "building" => {
                // Retain the public entity order, as in the original world.
                let g = building_shapes
                    .remove(e.id.as_str())
                    .with_context(|| format!("missing model geometry for building {}", e.id))?;
                let start = site.walls.len();
                site.walls.extend(polys(g)?);
                if registry.is_some() {
                    wall_ranges.insert(e.id.clone(), start..site.walls.len());
                }
            }
            "floor" => {
                let building = e
                    .parent
                    .as_deref()
                    .with_context(|| format!("missing parent for public floor {}", e.id))?;
                entity(building, "building")?;
                let level = e
                    .levels
                    .filter(|l| *l != 0)
                    .with_context(|| format!("missing signed levels for public floor {}", e.id))?;
                let key = FloorKey {
                    building: building.into(),
                    level,
                };
                ensure!(
                    floor_keys.insert(key.clone()),
                    "duplicate public building/level for {}",
                    e.id
                );
                floor_by_id.insert(e.id.as_str(), key);
            }
            "room" => {
                let floor = e
                    .parent
                    .as_deref()
                    .with_context(|| format!("missing parent for public room {}", e.id))?;
                entity(floor, "floor")?;
                rooms_by_floor.entry(floor).or_default().insert(&e.id);
            }
            _ => {}
        }
    }

    let mut floor_geometry = BTreeMap::new();
    for (id, floor) in model.floors {
        let key = floor_by_id
            .get(id.as_str())
            .with_context(|| format!("unknown public model floor: {id}"))?;
        ensure!(
            key.level == floor.level,
            "public model/entity level mismatch for {id}"
        );
        let mut rooms = rooms_by_floor.remove(id.as_str()).unwrap_or_default();
        let mut footprints = Vec::new();
        for room in floor.rooms {
            ensure!(
                rooms.remove(room.id.as_str()),
                "unknown, duplicate, or wrong-floor public room {} in {id}",
                room.id
            );
            footprints.push((room.id, polys(room.geometry)?));
        }
        ensure!(rooms.is_empty(), "missing public room geometry in {id}");
        let cores = floor
            .cores
            .into_iter()
            .map(|c| {
                let kind = match c.kind.as_str() {
                    "stairs" => PassageKind::Stairs,
                    "lift" => PassageKind::Lift,
                    _ => PassageKind::Path,
                };
                Ok(WalkCore {
                    kind,
                    shapes: polys(c.geometry)?,
                })
            })
            .collect::<Result<_>>()?;
        floor_geometry.insert(
            key.clone(),
            PhysicalFloor {
                plate: polys(floor.plate)?,
                cores,
                rooms: footprints,
            },
        );
    }

    let mut heights = BTreeMap::new();
    let mut positions = Vec::with_capacity(nodes.len());
    for Node(lng, lat, level, z, building) in nodes {
        ensure!(z.is_finite(), "invalid graph walking height");
        let xy = projection
            .local_xy([lng, lat])
            .context("invalid graph coordinates")?;
        let surface = if level == 0 {
            ensure!(
                building.is_none(),
                "exterior graph node cannot name a building"
            );
            WalkSurface::Outdoors
        } else {
            let key = FloorKey {
                building: building.context("indoor graph node has no building")?,
                level,
            };
            ensure!(
                floor_geometry.contains_key(&key),
                "missing public model geometry for graph floor {}/{}",
                key.building,
                key.level
            );
            let remembered = heights.entry(key.clone()).or_insert(z);
            ensure!(
                (*remembered - z).abs() <= 0.01,
                "mixed heights on one graph storey"
            );
            WalkSurface::Floor(key)
        };
        positions.push(WalkTarget { xy, surface });
    }
    let mut doors = DoorGeometry {
        exterior: registry.map(|_| BTreeMap::new()),
        wall_ranges,
        ..Default::default()
    };
    let mut room_apertures: BTreeMap<&str, Vec<&DoorAperture>> = BTreeMap::new();
    let mut door_edges = BTreeMap::<usize, Vec<usize>>::new();
    for (a, b, metres, modes, _, kind) in edges.iter().copied() {
        ensure!(
            metres.is_finite() && metres >= 0.,
            "invalid graph edge distance"
        );
        let start = positions.get(a).context("invalid graph edge node")?;
        let end = positions.get(b).context("invalid graph edge node")?;
        if modes & flags.walk == 0 {
            continue;
        }
        if start.surface == end.surface {
            if matches!(start.surface, WalkSurface::Outdoors) && kind == PassageKind::Stairs {
                site.steps.push([start.xy, end.xy]);
            } else if registry.is_some() && kind == PassageKind::Door && a != b {
                door_edges.entry(a).or_default().push(b);
                door_edges.entry(b).or_default().push(a);
            }
            continue;
        }
        site.connectors.push(WalkConnection {
            from: start.clone(),
            to: end.clone(),
            kind,
        });
    }
    if let Some(registry) = registry {
        for d in &registry.apertures {
            let key = FloorKey {
                building: d.building.clone(),
                level: d.level,
            };
            ensure!(
                floor_by_id.get(d.floor.as_str()) == Some(&key),
                "scene door/public floor mismatch for {}",
                d.id
            );
            let anchor = DVec2::from_array(
                projection
                    .local_xy(d.anchor)
                    .context("invalid doorway coordinates")?,
            );
            ensure!(
                d.center().distance(anchor) <= REFERENCE_TOLERANCE_M + 0.001,
                "doorway span and registered anchor disagree for {}",
                d.id
            );
            // Shapes can be drawn on a model-only storey, but never walked
            // when no actual graph height establishes that storey.
            if heights
                .get(&key)
                .is_none_or(|z| (z - d.base_m).abs() > 0.01)
            {
                continue;
            }
            if let Some(rid) = &d.room {
                ensure!(
                    entity(rid, "room")?.parent.as_deref() == Some(&d.floor),
                    "scene door/public room mismatch for {}",
                    d.id
                );
                if d.closed {
                    continue;
                }
                let coincident = |t: &WalkTarget| {
                    t.surface == WalkSurface::Floor(key.clone())
                        && DVec2::from_array(t.xy).distance(anchor) <= REFERENCE_TOLERANCE_M
                };
                if let Some(room_targets) = targets.get(rid) {
                    // A room may have several distinct public thresholds. Bind
                    // this aperture to exactly one of them, on its own floor;
                    // an ambiguous or malformed label cannot open a wall.
                    let floor = WalkSurface::Floor(key.clone());
                    if !room_targets
                        .iter()
                        .all(|i| positions.get(*i).is_some_and(|t| t.surface == floor))
                    {
                        continue;
                    }
                    let mut matched = room_targets.iter().filter(|i| coincident(&positions[**i]));
                    if let Some(target) = matched.next() {
                        if matched.next().is_none()
                            && door_edges.get(target).is_some_and(|peers| {
                                peers.iter().filter(|&&i| coincident(&positions[i])).count() == 1
                            })
                        {
                            room_apertures.entry(rid).or_default().push(d);
                        }
                    }
                }
            } else if let Some(id) = &d.entrance {
                // Published entities intentionally omit entrance labels.
                // The scoped graph target owns this ID and exact position;
                // if a host does include an entity, it must agree.
                ensure!(
                    identity.get(id.as_str()).is_none_or(|e| {
                        e.kind == "entrance" && e.parent.as_deref() == Some(&d.building)
                    }),
                    "scene door/public entrance mismatch for {}",
                    d.id
                );
                if targets.get(id).is_some_and(|indexes| {
                    indexes.iter().any(|&i| {
                        positions.get(i).is_some_and(|t| {
                            t.surface == WalkSurface::Outdoors
                                && DVec2::from_array(t.xy).distance(anchor) <= REFERENCE_TOLERANCE_M
                        })
                    })
                }) {
                    site.walls.extend(door_solids(d));
                    doors
                        .exterior
                        .as_mut()
                        .unwrap()
                        .entry(key)
                        .or_default()
                        .push(d.clone());
                }
            }
        }
    }

    // A drawn model-only floor with no graph height is not walkable.
    for (key, height_m) in heights {
        let PhysicalFloor {
            plate,
            cores,
            rooms,
        } = floor_geometry
            .remove(&key)
            .context("missing public graph floor geometry")?;
        let mut obstacles = doors
            .exterior
            .as_ref()
            .and_then(|e| e.get(&key))
            .into_iter()
            .flatten()
            .flat_map(door_solids)
            .collect::<Vec<_>>();
        for (id, shapes) in rooms {
            if let Some(candidates) = room_apertures.get(id.as_str()) {
                if let Some(walls) = room_walls(&shapes, candidates)? {
                    doors.barriers.entry(key.clone()).or_default().extend(walls);
                    obstacles.extend(candidates.iter().flat_map(|d| door_solids(d)));
                    continue;
                }
            }
            obstacles.extend(shapes);
        }
        site.floors.push(WalkFloor {
            key,
            height_m,
            plate,
            cores,
            obstacles,
        });
    }
    Ok((site, doors))
}

fn door_solids(door: &DoorAperture) -> impl Iterator<Item = WalkPolygon> + '_ {
    door.boxes().filter(|piece| piece.up[0] == 0.).map(|piece| {
        WalkPolygon(vec![door
            .box_plan(piece)
            .into_iter()
            .map(|p| p.to_array())
            .collect()])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::Terrain;
    use serde_json::{json, Value};

    fn release() -> (Value, Value, Value) {
        let square = json!({"type":"Polygon","coordinates":[[
            [117.0,31.0],[117.001,31.0],[117.001,31.001],[117.0,31.001],[117.0,31.0],
        ]]});
        (
            json!([
                {"id":"c","kind":"campus"},
                {"id":"c/b","kind":"building","levels":3},
                {"id":"c/b/-1","kind":"floor","levels":-1,"parent":"c/b"},
                {"id":"c/b/2","kind":"floor","levels":2,"parent":"c/b"},
                {"id":"c/r","kind":"room","parent":"c/b/-1"},
            ]),
            json!({"campus":"c","buildings":[{"id":"c/b","geometry":square}],"floors":{
                "c/b/-1":{"level":-1,"plate":square,"cores":[],"rooms":[{"id":"c/r","geometry":square}]},
                "c/b/2":{"level":2,"plate":square,"cores":[],"rooms":[]},
            }}),
            json!({"format":"wayfind-graph/2","flags":{"walk":1},"nodes":[
                [117.0,31.0,0,12.0],
                [117.0,31.0,-1,8.0,"c/b"],
                [117.0005,31.0,-1,8.0,"c/b"],
            ],"edges":[[1,2,47.0,1,0,"path"]]}),
        )
    }

    fn decode(e: &Value, m: &Value, n: &Value) -> Result<WalkSite> {
        let terrain = Terrain::from_triangles(std::iter::empty());
        let projection = CameraModel::new([500_000., 3_430_000.], &terrain)?;
        walk_site(
            &projection,
            &e.to_string(),
            &m.to_string(),
            &n.to_string(),
            None,
        )
        .map(|p| p.0)
    }

    #[test]
    fn room_aperture_requires_typed_matching_identity_and_full_swept_width() {
        use super::super::geometry::Region;
        use crate::doors::DoorMaterials;
        let (e, mut m, mut n) = release();
        let room = [
            [117.0002, 31.0002],
            [117.0004, 31.0002],
            [117.0004, 31.0004],
            [117.0002, 31.0004],
            [117.0002, 31.0002],
        ];
        m["floors"]["c/b/-1"]["rooms"][0]["geometry"] =
            json!({"type":"Polygon","coordinates":[room]});
        let anchor = [117.0003, 31.0002];
        for _ in 0..2 {
            n["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!([anchor[0], anchor[1], -1, 8., "c/b"]));
        }
        n["targets"] = json!({"c/r":[3]});
        n["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!([3, 4, 0., 1, -1, "door"]));
        let terrain = Terrain::from_triangles(std::iter::empty());
        let projection = CameraModel::new([500_000., 3_430_000.], &terrain).unwrap();
        let local = |p| DVec2::from_array(projection.local_xy(p).unwrap());
        let [a, b] = [local(room[0]), local(room[1])];
        let u = (b - a).normalize();
        let center = a + u * (local(anchor) - a).dot(u);
        let span = [center - u * 0.45, center + u * 0.45].map(|p| p.to_array());
        let mut registry = DoorRegistry {
            format: "twinview-doors/1".into(),
            materials: DoorMaterials { frame: 0, leaf: 0 },
            apertures: vec![DoorAperture {
                id: "c/r/door/01".into(),
                building: "c/b".into(),
                floor: "c/b/-1".into(),
                level: -1,
                room: Some("c/r".into()),
                entrance: None,
                inferred: true,
                closed: false,
                anchor,
                span,
                base_m: 8.,
                height_m: 2.08,
                leaves: 1,
                reveal_m: None,
                shell_setback_m: None,
                jamb_depths_m: None,
                hinge_at_end: false,
            }],
        };
        let check = |reg: &DoorRegistry, graph: &Value| {
            let (mut site, mut extra) = walk_site(
                &projection,
                &e.to_string(),
                &m.to_string(),
                &graph.to_string(),
                Some(reg),
            )
            .unwrap();
            let f = site.floors.pop().unwrap();
            Region::with_barriers(
                Some(f.plate),
                f.obstacles,
                extra.barriers.remove(&f.key).unwrap_or_default(),
            )
            .unwrap()
        };
        let passage = |region: &Region, offset: f64| {
            let a = center + u * offset - u.perp() * 0.8;
            let b = a + u.perp() * 1.6;
            region.clamp_contact(a, b - a, 0.24).distance(b) < 1e-6
        };
        let open = check(&registry, &n);
        assert!(passage(&open, 0.), "reach the opened room with a full disc");
        assert!(
            !passage(&open, 0.35),
            "frame and adjacent wall are never globally ignored"
        );
        assert!(
            !passage(&open, 2.),
            "room wall away from the opening must remain intact"
        );
        let mut fake = n.clone();
        fake["edges"][1][5] = json!("path");
        assert!(
            !passage(&check(&registry, &fake), 0.),
            "an ordinary graph edge cannot realize a room door"
        );
        fake = n.clone();
        fake["targets"]["c/r"] = json!([2]);
        assert!(
            !passage(&check(&registry, &fake), 0.),
            "the room target must identify this specific threshold"
        );
        // A second independently drawn threshold on the same wall must
        // neither disable the first nor open the wall between them.
        let mut two = n.clone();
        let second = [117.00035, 31.0002];
        for _ in 0..2 {
            two["nodes"]
                .as_array_mut()
                .unwrap()
                .push(json!([second[0], second[1], -1, 8., "c/b"]));
        }
        two["targets"]["c/r"] = json!([5, 3]); // label order is immaterial
        two["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!([5, 6, 0., 1, -1, "door"]));
        let delta = (local(second) - local(anchor)).dot(u);
        let mut reg2 = registry.clone();
        let mut door2 = reg2.apertures[0].clone();
        door2.id = "c/r/door/02".into();
        door2.anchor = second;
        door2.span = door2
            .span
            .map(|p| (DVec2::from_array(p) + u * delta).to_array());
        reg2.apertures.push(door2);
        let both = check(&reg2, &two);
        assert!(passage(&both, 0.) && passage(&both, delta));
        assert!(!passage(&both, delta * 0.5));
        reg2.apertures[1].closed = true;
        let one = check(&reg2, &two);
        assert!(passage(&one, 0.) && !passage(&one, delta));
        two["targets"]["c/r"] = json!([3, 3, 5]);
        assert!(!passage(&check(&reg2, &two), 0.), "ambiguous anchor");
        two["targets"]["c/r"] = json!([3, 9999]);
        assert!(!passage(&check(&reg2, &two), 0.), "invalid target");
        registry.apertures[0].closed = true;
        assert!(!passage(&check(&registry, &n), 0.));
        registry.apertures[0].closed = false;
        registry.apertures[0].span = [center - u * 0.23, center + u * 0.23].map(|v| v.to_array());
        assert!(
            !passage(&check(&registry, &n), 0.),
            "thin renderer gap cannot admit a wider disc"
        );
    }

    #[test]
    fn released_norms_preserve_signed_level_exact_id_and_graph_datum() {
        let (e, m, n) = release();
        let site = decode(&e, &m, &n).unwrap();
        assert_eq!(site.walls.len(), 1);
        assert_eq!(
            site.floors.len(),
            1,
            "model-only floor has no physical height"
        );
        let floor = &site.floors[0];
        assert_eq!(floor.key.building, "c/b");
        assert_eq!(floor.key.level, -1);
        assert_eq!(floor.height_m, 8.);
        assert_eq!(floor.plate.len(), 1);
        assert_eq!(floor.obstacles.len(), 1);
        assert!(site.connectors.is_empty());
    }

    #[test]
    fn wrong_id_wrong_level_missing_room_and_unusable_geometries_fail_closed() {
        let (e, m, n) = release();
        for change in [
            ("building", "unknown public entity ID"),
            ("level", "level mismatch"),
            ("room", "wrong-floor public room"),
            ("missing room", "missing public room geometry"),
            (
                "missing floor",
                "missing public model geometry for graph floor",
            ),
            ("open ring", "needs closed WGS84 rings"),
            ("empty polygon", "missing public walking geometry"),
        ] {
            let (what, expected) = change;
            let mut bad = m.clone();
            match what {
                "building" => bad["buildings"][0]["id"] = json!("other"),
                "level" => bad["floors"]["c/b/-1"]["level"] = json!(1),
                "room" => bad["floors"]["c/b/-1"]["rooms"][0]["id"] = json!("c/b/2"),
                "missing room" => bad["floors"]["c/b/-1"]["rooms"] = json!([]),
                "missing floor" => {
                    bad["floors"].as_object_mut().unwrap().remove("c/b/-1");
                }
                "open ring" => {
                    bad["buildings"][0]["geometry"]["coordinates"][0]
                        .as_array_mut()
                        .unwrap()
                        .pop();
                }
                "empty polygon" => {
                    bad["buildings"][0]["geometry"] =
                        json!({"type":"MultiPolygon","coordinates":[]})
                }
                _ => unreachable!(),
            }
            let error = decode(&e, &bad, &n).err().expect(what);
            assert!(format!("{error:#}").contains(expected), "{what}: {error:#}");
        }
    }

    #[test]
    fn published_reader_does_not_fall_back_to_author_or_legacy_graph_shapes() {
        let (e, m, n) = release();
        let mut raw = e.clone();
        raw[2].as_object_mut().unwrap().remove("levels");
        raw[2]["level"] = json!(-1);
        assert!(
            format!("{:#}", decode(&raw, &m, &n).err().unwrap()).contains("missing signed levels")
        );
        assert!(format!("{:#}", decode(&e, &m["floors"], &n).err().unwrap())
            .contains("invalid public model.json"));
        let mut bad = n.clone();
        bad["format"] = json!("wayfind-graph/1");
        assert!(decode(&e, &m, &bad).is_err());
        let mut bad = n.clone();
        bad["nodes"][2][3] = json!(0.);
        assert!(format!("{:#}", decode(&e, &m, &bad).err().unwrap()).contains("mixed heights"));
        let mut bad = n.clone();
        bad["nodes"][2][3] = Value::Null;
        assert!(decode(&e, &m, &bad).is_err());
        let mut bad = n.clone();
        bad["flags"]["walk"] = json!(2);
        assert!(decode(&e, &m, &bad).is_err());
        let mut bad = n.clone();
        bad["edges"][0][1] = json!(9);
        assert!(format!("{:#}", decode(&e, &m, &bad).err().unwrap())
            .contains("invalid graph edge node"));
    }

    #[test]
    fn duplicate_public_floor_and_duplicate_normalized_identity_are_rejected() {
        let (mut e, m, n) = release();
        let floor = &m["floors"]["c/b/-1"];
        let raw = format!(r#"{{"buildings":[],"floors":{{"dup":{floor},"dup":{floor}}}}}"#);
        let err = serde_json::from_str::<CampusModel>(&raw).err().unwrap();
        assert!(err.to_string().contains("duplicate public model floor ID"));
        let duplicate = e[1].clone();
        e.as_array_mut().unwrap().push(duplicate);
        assert!(format!("{:#}", decode(&e, &m, &n).err().unwrap())
            .contains("duplicate public entity ID"));
    }
}
