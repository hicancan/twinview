//! Decode one campus publication; the authoring entities and indoor export are
//! not alternate runtime shapes.
use super::{
    FloorKey, PassageKind, WalkConnection, WalkCore, WalkFloor, WalkPolygon, WalkSite, WalkSurface,
    WalkTarget,
};
use crate::{camera::CameraModel, overlay::FloorGeometry};
use anyhow::{ensure, Context, Result};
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
    obstacles: Vec<WalkPolygon>,
}

pub(super) fn walk_site(
    projection: &CameraModel<'_>,
    entities: &str,
    model: &str,
    network: &str,
) -> Result<WalkSite> {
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
    } = serde_json::from_str(network).context("invalid public network.json")?;
    ensure!(
        format == "wayfind-graph/2" && flags.walk == 1,
        "walking requires Wayfind graph/2 with its canonical walk flag"
    );
    ensure!(
        nodes.len() + edges.len() + entities.len() <= MAX_WORLD_ITEMS,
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
                site.walls.extend(polys(g)?);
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
        let mut obstacles = Vec::new();
        for room in floor.rooms {
            ensure!(
                rooms.remove(room.id.as_str()),
                "unknown, duplicate, or wrong-floor public room {} in {id}",
                room.id
            );
            obstacles.extend(polys(room.geometry)?);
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
                obstacles,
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
    // A drawn model-only floor with no graph height is not walkable.
    for (key, height_m) in heights {
        let PhysicalFloor {
            plate,
            cores,
            obstacles,
        } = floor_geometry
            .remove(&key)
            .context("missing public graph floor geometry")?;
        site.floors.push(WalkFloor {
            key,
            height_m,
            plate,
            cores,
            obstacles,
        });
    }
    for (a, b, metres, modes, _name, kind) in edges {
        ensure!(
            metres.is_finite() && metres >= 0.,
            "invalid graph edge distance"
        );
        let a = positions.get(a).context("invalid graph edge node")?;
        let b = positions.get(b).context("invalid graph edge node")?;
        if modes & flags.walk == 0 {
            continue;
        }
        if a.surface == b.surface {
            if matches!(a.surface, WalkSurface::Outdoors) && kind == PassageKind::Stairs {
                site.steps.push([a.xy, b.xy]);
            }
            continue;
        }
        site.connectors.push(WalkConnection {
            from: a.clone(),
            to: b.clone(),
            kind,
        });
    }
    Ok(site)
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
        walk_site(&projection, &e.to_string(), &m.to_string(), &n.to_string())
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
