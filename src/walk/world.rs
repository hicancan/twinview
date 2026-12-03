//! Walking support from caller-authored footprints and validated route loci.
use super::geometry::{Polygon, Region};
use super::WalkPolygon;
use crate::{camera::CameraModel, overlay::FloorGeometry, scene::Scene, terrain::Terrain};
use anyhow::{ensure, Context, Result};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const PORTAL_TOLERANCE: f64 = 0.08;
const MAX_WORLD_ITEMS: usize = 1_000_000;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FloorKey {
    pub building: String,
    pub level: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WalkSurface {
    #[default]
    Outdoors,
    Floor(FloorKey),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkTarget {
    pub xy: [f64; 2],
    pub surface: WalkSurface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassageKind {
    Path,
    Door,
    Stairs,
    Lift,
}

#[derive(Clone, Debug)]
pub struct WalkCore {
    pub kind: PassageKind,
    pub shapes: Vec<WalkPolygon>,
}

#[derive(Clone, Debug)]
pub struct WalkFloor {
    pub key: FloorKey,
    pub height_m: f64,
    pub plate: Vec<WalkPolygon>,
    pub obstacles: Vec<WalkPolygon>,
    pub cores: Vec<WalkCore>,
}

#[derive(Clone, Debug)]
pub struct WalkConnection {
    pub from: WalkTarget,
    pub to: WalkTarget,
    pub kind: PassageKind,
}

/// Optional independently registered door panel in local XY and metres above its floor.
/// Point-only inferred room targets are deliberately not panels.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomDoor {
    pub floor: FloorKey,
    pub room: String,
    pub ends: [[f64; 2]; 2],
    pub height_m: f64,
}

#[derive(Default)]
pub struct WalkSite {
    pub walls: Vec<WalkPolygon>,
    pub floors: Vec<WalkFloor>,
    pub connectors: Vec<WalkConnection>,
    pub steps: Vec<[[f64; 2]; 2]>,
    pub doors: Vec<RoomDoor>,
}

struct Floor {
    key: FloorKey,
    height: f64,
    region: Region,
    core: Vec<(PassageKind, Polygon)>,
}
impl Floor {
    fn cores_near(&self, kind: PassageKind, point: DVec2) -> impl Iterator<Item = &Polygon> {
        self.core
            .iter()
            .filter(move |(k, p)| *k == kind && p.gap(point) <= PORTAL_TOLERANCE)
            .map(|(_, p)| p)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Foot {
    pub position: DVec3,
    pub layer: usize,
}
impl Foot {
    pub fn xy(self) -> DVec2 {
        self.position.truncate()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Connector {
    pub portals: [Foot; 2],
    pub kind: PassageKind,
    pub lift_center: Option<DVec2>,
}
impl Connector {
    pub fn orientation(self, from: usize) -> Option<[Foot; 2]> {
        if self.portals[0].layer == from {
            Some(self.portals)
        } else if self.portals[1].layer == from {
            Some([self.portals[1], self.portals[0]])
        } else {
            None
        }
    }
}

struct SiteSurface {
    bounds: [f64; 4],
    tiles: Vec<usize>,
}

pub struct WalkWorld {
    dry: Terrain,
    exterior: Region,
    floors: Vec<Floor>,
    by_key: BTreeMap<FloorKey, usize>,
    pub(crate) connectors: Vec<Connector>,
    doors: Vec<RoomDoor>,
    steps: Vec<[DVec2; 2]>,
    unavailable: usize,
    site_surface: Option<SiteSurface>,
}

impl WalkWorld {
    /// Fixtures or other author adapters can supply exact local metre geometry directly.
    pub fn new(dry_terrain: Terrain, site: WalkSite) -> Result<Self> {
        ensure!(
            site.floors.len() <= 8192 && site.connectors.len() <= 131_072,
            "walking site budget exceeded"
        );
        let mut world = Self {
            dry: dry_terrain,
            exterior: Region::new(None, site.walls)?,
            floors: Vec::with_capacity(site.floors.len()),
            by_key: BTreeMap::new(),
            connectors: Vec::new(),
            doors: Vec::new(),
            steps: site
                .steps
                .into_iter()
                .map(|s| s.map(DVec2::from_array))
                .collect(),
            unavailable: 0,
            site_surface: None,
        };
        for floor in site.floors {
            ensure!(
                !floor.key.building.is_empty()
                    && floor.key.level != 0
                    && floor.height_m.is_finite()
                    && !floor.plate.is_empty(),
                "walking floor needs a stable key, height and plate"
            );
            let mut obstacles = floor.obstacles;
            let mut core = Vec::new();
            for part in floor.cores {
                for shape in part.shapes {
                    if matches!(part.kind, PassageKind::Stairs | PassageKind::Lift) {
                        core.push((part.kind, Polygon::new(shape.clone())?));
                    }
                    obstacles.push(shape);
                }
            }
            ensure!(
                world
                    .by_key
                    .insert(floor.key.clone(), world.floors.len() + 1)
                    .is_none(),
                "duplicate walking floor"
            );
            world.floors.push(Floor {
                key: floor.key,
                height: floor.height_m,
                region: Region::new(Some(floor.plate), obstacles)?,
                core,
            });
        }
        for c in site.connectors {
            if let Some(connector) = world.validate(c) {
                world.connectors.push(connector);
            } else {
                world.unavailable += 1;
            }
        }
        world.set_room_doors(site.doors)?;
        Ok(world)
    }

    /// Install explicitly registered panels. Point-only routing inferences are
    /// not sufficient to supply panel width, height and orientation.
    pub fn set_room_doors(&mut self, doors: Vec<RoomDoor>) -> Result<()> {
        ensure!(doors.len() <= 65_536, "walking door budget exceeded");
        for door in &doors {
            let ends = door.ends.map(DVec2::from_array);
            ensure!(
                self.by_key.contains_key(&door.floor)
                    && !door.room.is_empty()
                    && ends.iter().all(|p| p.is_finite())
                    && (0.25..=4.).contains(&ends[0].distance(ends[1]))
                    && (0.5..=5.).contains(&door.height_m),
                "invalid registered room door"
            );
        }
        self.doors = doors;
        Ok(())
    }

    /// Read the existing entity collection, indoor plates/cores and Wayfind v2
    /// graph. Missing plates, outdoor joins or matching cores are not bridged.
    pub fn from_artifacts(
        scene: &Scene,
        entities: &str,
        indoor: &str,
        graph: &str,
    ) -> Result<Self> {
        let model = CameraModel::from_scene(scene)?;
        let site = artifacts(&model, entities, indoor, graph)?;
        let bounds = scene.manifest.chunks.iter().fold(
            [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            |[x0, y0, x1, y1], c| {
                let [l, b, r, t] = c.bounds.map(f64::from);
                [x0.min(l), y0.min(b), x1.max(r), y1.max(t)]
            },
        );
        let bounds = if bounds.iter().all(|x| x.is_finite()) {
            bounds
        } else {
            [-10_000., -10_000., 10_000., 10_000.]
        };
        let bounds = [
            bounds[0] - 400.,
            bounds[1] - 400.,
            bounds[2] + 400.,
            bounds[3] + 400.,
        ];
        let tiles = scene.overlay_walk_tiles(bounds);
        let mut result = Self::new(scene.overlay_walk_surface(bounds, &tiles), site)?;
        result.site_surface = Some(SiteSurface { bounds, tiles });
        Ok(result)
    }

    /// Newly loaded authored decks affect this world only after their real
    /// support faces arrive. A fixed footprint world does not follow render LOD.
    pub fn refresh_support(&mut self, scene: &Scene) -> bool {
        let Some(site) = self.site_surface.as_mut() else {
            return false;
        };
        let tiles = scene.overlay_walk_tiles(site.bounds);
        if tiles == site.tiles {
            return false;
        }
        self.dry = scene.overlay_walk_surface(site.bounds, &tiles);
        site.tiles = tiles;
        true
    }

    pub fn usable_connections(&self) -> usize {
        self.connectors.len()
    }
    pub fn withheld_connections(&self) -> usize {
        self.unavailable
    }
    pub fn floor_count(&self) -> usize {
        self.floors.len()
    }

    pub(crate) fn layer(&self, space: &WalkSurface) -> Option<usize> {
        match space {
            WalkSurface::Outdoors => Some(0),
            WalkSurface::Floor(key) => self.by_key.get(key).copied(),
        }
    }
    pub(crate) fn label(&self, layer: usize) -> WalkSurface {
        if layer == 0 {
            WalkSurface::Outdoors
        } else {
            WalkSurface::Floor(self.floors[layer - 1].key.clone())
        }
    }
    pub(crate) fn floor_height(&self, layer: usize) -> Option<f64> {
        self.floors.get(layer.checked_sub(1)?).map(|f| f.height)
    }
    pub(crate) fn surface_height(&self, layer: usize, xy: DVec2) -> Option<f64> {
        self.support(layer, xy, 0., None)
    }
    fn region(&self, layer: usize) -> &Region {
        if layer == 0 {
            &self.exterior
        } else {
            &self.floors[layer - 1].region
        }
    }
    pub(crate) fn place(&self, target: &WalkTarget, radius: f64) -> Option<Foot> {
        let layer = self.layer(&target.surface)?;
        let xy = DVec2::from_array(target.xy);
        self.support(layer, xy, radius, None).map(|z| Foot {
            position: xy.extend(z),
            layer,
        })
    }
    pub(crate) fn can_stand(&self, layer: usize, xy: DVec2, radius: f64) -> bool {
        self.support(layer, xy, radius, None).is_some()
    }
    fn support(&self, layer: usize, xy: DVec2, radius: f64, previous: Option<f64>) -> Option<f64> {
        if !xy.is_finite() || !self.region(layer).clear(xy, radius) {
            return None;
        }
        if layer != 0 {
            return Some(self.floors[layer - 1].height);
        }
        // Keep the foot disc on dry represented support, not merely its centre.
        let elevation = |p: DVec2| {
            if let Some(z) = previous {
                self.dry.height_between(p.to_array(), z - 0.35, z + 0.35)
            } else {
                self.dry.height(p.to_array())
            }
        };
        let z = elevation(xy)?;
        if radius > 0. {
            for dir in [DVec2::X, DVec2::Y, DVec2::NEG_X, DVec2::NEG_Y] {
                let Some(side) = elevation(xy + dir * radius * 0.9) else {
                    return None;
                };
                if (side - z).abs() > 0.45 {
                    return None;
                }
            }
        }
        Some(z)
    }

    fn step_zone(&self, xy: DVec2) -> bool {
        self.steps.iter().any(|[a, b]| {
            let q = *b - *a;
            let t = ((xy - *a).dot(q) / q.length_squared().max(1e-10)).clamp(0., 1.);
            xy.distance_squared(*a + q * t) <= 0.8 * 0.8
        })
    }

    /// One small movement substep. The centre cannot tunnel through a wall
    /// even if its endpoint is legal; grading checks never invent missing terrain.
    pub(crate) fn move_foot(
        &self,
        from: Foot,
        delta: DVec2,
        radius: f64,
        max_slope: f64,
        step_m: f64,
    ) -> Foot {
        let start = from.xy();
        let end = self.region(from.layer).clamp_contact(start, delta, radius);
        if end.distance_squared(start) < 1e-14 {
            return from;
        }
        let sample = |p: DVec2| {
            let z = self.support(from.layer, p, radius, Some(from.position.z))?;
            let rise = (z - from.position.z).abs();
            let limit = max_slope * p.distance(start) + 0.0018;
            (from.layer != 0 || rise <= limit || (rise <= step_m && self.step_zone(p))).then_some(
                Foot {
                    layer: from.layer,
                    position: p.extend(z),
                },
            )
        };
        if let Some(next) = sample(end) {
            return next;
        }
        let mut best = from;
        let (mut lower, mut upper) = (0., 1.);
        for _ in 0..9 {
            let t = (lower + upper) * 0.5;
            if let Some(next) = sample(start.lerp(end, t)) {
                best = next;
                lower = t;
            } else {
                upper = t;
            }
        }
        best
    }

    /// Ground tap tests only the active surface. A dry point behind a wall is
    /// still rejected by the path-continuity check before walking starts.
    pub(crate) fn target_on_ray(
        &self,
        layer: usize,
        origin: DVec3,
        ray: DVec3,
        reach: f64,
    ) -> Option<WalkTarget> {
        let p = if layer == 0 {
            self.dry.intersect(origin, ray, 0.025, reach)?
        } else {
            let z = self.floors[layer - 1].height;
            let t = (z - origin.z) / ray.z;
            if !(0.025..=reach).contains(&t) {
                return None;
            }
            origin + ray * t
        };
        let xy = p.truncate();
        self.region(layer).clear(xy, 0.).then(|| WalkTarget {
            xy: xy.to_array(),
            surface: self.label(layer),
        })
    }

    /// Nearest registered panel on the current storey, no invented door pick
    /// from a room's inferred routing point.
    pub(crate) fn hit_door(
        &self,
        layer: usize,
        origin: DVec3,
        ray: DVec3,
        maximum: f64,
    ) -> Option<(&RoomDoor, f64)> {
        let f = self.floors.get(layer.checked_sub(1)?)?;
        self.doors
            .iter()
            .filter(|d| d.floor == f.key)
            .filter_map(|d| {
                let [a, b] = d.ends.map(DVec2::from_array);
                let ab = b - a;
                let normal = ab.perp().normalize();
                let denominator = ray.truncate().dot(normal);
                if denominator.abs() < 1e-8 {
                    return None;
                }
                let t = (a - origin.truncate()).dot(normal) / denominator;
                if !(0.03..=maximum).contains(&t) {
                    return None;
                }
                let p = origin + ray * t;
                let along = (p.truncate() - a).dot(ab) / ab.length_squared();
                ((0. ..=1.).contains(&along) && (0. ..=d.height_m).contains(&(p.z - f.height)))
                    .then_some((d, t))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn validate(&self, c: WalkConnection) -> Option<Connector> {
        let portal = |target: &WalkTarget| {
            let layer = self.layer(&target.surface)?;
            let point = DVec2::from_array(target.xy);
            if !point.is_finite() {
                return None;
            }
            let height = if layer != 0 {
                self.floors[layer - 1].height
            } else {
                // A rounded threshold may lie at the last centimetre of the
                // dry triangle; it must still have real support close by.
                self.dry.height(point.to_array()).or_else(|| {
                    [DVec2::X, DVec2::Y, DVec2::NEG_X, DVec2::NEG_Y]
                        .into_iter()
                        .find_map(|dir| self.dry.height((point + dir * 0.025).to_array()))
                })?
            };
            Some(Foot {
                position: point.extend(height),
                layer,
            })
        };
        let [a, b] = [portal(&c.from)?, portal(&c.to)?];
        if a.layer == b.layer {
            return None;
        }
        let mut lift_center = None;
        match c.kind {
            PassageKind::Door => {
                if (a.layer == 0) == (b.layer == 0)
                    || (a.position.z - b.position.z).abs() > 0.30
                    || a.xy().distance(b.xy()) > 0.35
                {
                    return None;
                }
                let inner = if a.layer == 0 { b } else { a };
                if self.region(inner.layer).rim_gap(inner.xy()) > 0.25 {
                    return None;
                }
            }
            PassageKind::Stairs | PassageKind::Lift => {
                let aa = self.floors.get(a.layer.checked_sub(1)?)?;
                let bb = self.floors.get(b.layer.checked_sub(1)?)?;
                let ordinal = |n: i32| if n < 0 { n } else { n - 1 };
                if aa.key.building != bb.key.building
                    || (aa.height - bb.height).abs() < 0.05
                    || (c.kind == PassageKind::Stairs
                        && (ordinal(aa.key.level) - ordinal(bb.key.level)).abs() != 1)
                {
                    return None;
                }
                // Pair only stops on an overlapping core with a supported track.
                for ga in aa.cores_near(c.kind, a.xy()) {
                    for gb in bb.cores_near(c.kind, b.xy()) {
                        let in_both =
                            |p| ga.gap(p) < PORTAL_TOLERANCE && gb.gap(p) < PORTAL_TOLERANCE;
                        let centre = [ga.center_hint(), gb.center_hint(), a.xy().lerp(b.xy(), 0.5)]
                            .into_iter()
                            .find(|p| in_both(*p) && ga.contains(*p) && gb.contains(*p));
                        if let Some(mid) = centre {
                            let inside = |ga: &Polygon, p: DVec2, q: DVec2| {
                                (0..=16).all(|i| {
                                    ga.gap(p.lerp(q, f64::from(i) / 16.)) <= PORTAL_TOLERANCE
                                })
                            };
                            if inside(ga, a.xy(), mid) && inside(gb, mid, b.xy()) {
                                lift_center = Some(mid);
                                break;
                            }
                        }
                    }
                    if lift_center.is_some() {
                        break;
                    }
                }
                lift_center?;
            }
            PassageKind::Path => return None,
        }
        Some(Connector {
            portals: [a, b],
            kind: c.kind,
            lift_center,
        })
    }

    /// Find a point on the correct side of the target portal, never across
    /// another wall or on a missing floor. Prefer the current approach heading.
    pub(crate) fn stage(&self, portal: Foot, towards: DVec2, radius: f64) -> Option<Foot> {
        if let Some(z) = self.support(portal.layer, portal.xy(), radius, Some(portal.position.z)) {
            return Some(Foot {
                layer: portal.layer,
                position: portal.xy().extend(z),
            });
        }
        let heading = (towards - portal.xy()).normalize_or_zero();
        let offset = if heading.length_squared() > 0. {
            heading.to_angle()
        } else {
            0.
        };
        for reach in [radius + 0.02, radius + 0.10, radius + 0.20] {
            for i in 0..24 {
                let n = (i + 1) / 2;
                let sign = if i % 2 == 0 { -1. } else { 1. };
                let theta = offset + f64::from(n) * sign * std::f64::consts::TAU / 24.;
                let xy = portal.xy() + DVec2::from_angle(theta) * reach;
                if let Some(z) = self.support(portal.layer, xy, radius, Some(portal.position.z)) {
                    return Some(Foot {
                        layer: portal.layer,
                        position: xy.extend(z),
                    });
                }
            }
        }
        None
    }
}

#[derive(Deserialize)]
struct Entity {
    id: String,
    kind: String,
    parent: Option<String>,
    level: Option<i32>,
    geometry: Option<serde_json::Value>,
}
#[derive(Deserialize)]
struct FloorGeometryRecord {
    plate: Option<FloorGeometry>,
    #[serde(default)]
    cores: Vec<CoreGeometry>,
}
#[derive(Deserialize)]
struct CoreGeometry {
    kind: String,
    geometry: FloorGeometry,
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

fn artifacts(
    model: &CameraModel<'_>,
    entities: &str,
    indoor: &str,
    graph: &str,
) -> Result<WalkSite> {
    let entity: Vec<Entity> = serde_json::from_str(entities)?;
    let indoor: BTreeMap<String, FloorGeometryRecord> = serde_json::from_str(indoor)?;
    let Graph {
        format,
        nodes,
        edges,
        flags,
    } = serde_json::from_str(graph)?;
    ensure!(
        format == "wayfind-graph/2" && flags.walk != 0,
        "walking requires Wayfind graph v2"
    );
    ensure!(
        nodes.len() + edges.len() + entity.len() <= MAX_WORLD_ITEMS,
        "walking source budget exceeded"
    );
    let wall_feature = |g: FloorGeometry| -> Result<Vec<WalkPolygon>> {
        let polys = match g {
            FloorGeometry::Polygon(x) => vec![x],
            FloorGeometry::MultiPolygon(x) => x,
        };
        polys
            .into_iter()
            .map(|poly| {
                poly.into_iter()
                    .map(|ring| {
                        ring.into_iter()
                            .map(|c| {
                                model
                                    .local_xy(c)
                                    .context("invalid walking longitude/latitude")
                            })
                            .collect::<Result<Vec<_>>>()
                    })
                    .collect::<Result<Vec<_>>>()
                    .map(WalkPolygon)
            })
            .collect()
    };
    let mut site = WalkSite::default();
    let mut floor_id = BTreeMap::new();
    let mut rooms = BTreeMap::<String, Vec<WalkPolygon>>::new();
    for e in entity {
        match (e.kind.as_str(), e.level, e.parent, e.geometry) {
            ("building", _, _, Some(g)) => {
                site.walls.extend(wall_feature(serde_json::from_value(g)?)?)
            }
            ("floor", Some(level), Some(building), _) if level != 0 => {
                floor_id.insert(FloorKey { building, level }, e.id);
            }
            ("room", _, Some(parent), Some(g)) => {
                rooms
                    .entry(parent)
                    .or_default()
                    .extend(wall_feature(serde_json::from_value(g)?)?);
            }
            _ => (),
        }
    }

    let mut heights = BTreeMap::new();
    let mut positions = Vec::with_capacity(nodes.len());
    for Node(lng, lat, level, z, building) in nodes {
        ensure!(z.is_finite(), "invalid graph walking height");
        let xy = model
            .local_xy([lng, lat])
            .context("invalid graph coordinates")?;
        let surface = if level == 0 {
            WalkSurface::Outdoors
        } else {
            let key = FloorKey {
                building: building.context("indoor graph node has no building")?,
                level,
            };
            let remembered = heights.entry(key.clone()).or_insert(z);
            ensure!(
                (*remembered - z).abs() <= 0.01,
                "mixed heights on one graph storey"
            );
            WalkSurface::Floor(key)
        };
        positions.push(WalkTarget { xy, surface });
    }
    let mut usable = BTreeSet::new();
    for (key, height_m) in heights {
        let Some(id) = floor_id.get(&key) else {
            continue;
        };
        let Some(geom) = indoor.get(id) else {
            continue;
        };
        let Some(plate) = geom.plate.clone() else {
            continue;
        };
        let mut cores = Vec::with_capacity(geom.cores.len());
        for c in &geom.cores {
            let kind = match c.kind.as_str() {
                "stairs" => PassageKind::Stairs,
                "lift" => PassageKind::Lift,
                _ => PassageKind::Path,
            };
            cores.push(WalkCore {
                kind,
                shapes: wall_feature(c.geometry.clone())?,
            });
        }
        usable.insert(key.clone());
        site.floors.push(WalkFloor {
            key,
            height_m,
            plate: wall_feature(plate)?,
            cores,
            obstacles: rooms.remove(id).unwrap_or_default(),
        });
    }
    for (a, b, metres, modes, _name, kind) in edges {
        ensure!(
            metres.is_finite() && metres >= 0.,
            "invalid graph edge distance"
        );
        if modes & flags.walk == 0 {
            continue;
        }
        let a = positions.get(a).context("invalid graph edge node")?;
        let b = positions.get(b).context("invalid graph edge node")?;
        if a.surface == b.surface {
            if matches!(a.surface, WalkSurface::Outdoors) && kind == PassageKind::Stairs {
                site.steps.push([a.xy, b.xy]);
            }
            continue;
        }
        if [&a.surface, &b.surface]
            .into_iter()
            .any(|s| matches!(s, WalkSurface::Floor(key) if !usable.contains(key)))
        {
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
