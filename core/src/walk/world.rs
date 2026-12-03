//! Walking support from caller-authored footprints and validated route loci.
use super::geometry::{Polygon, Region};
use super::WalkPolygon;
use crate::doors::DoorAperture;
use crate::{
    camera::CameraModel,
    scene::Scene,
    terrain::{StepEdge, Terrain},
};
use anyhow::{ensure, Result};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const PORTAL_TOLERANCE: f64 = 0.08;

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
    /// Optional author annotations; never grant an exception to measured support.
    pub steps: Vec<[[f64; 2]; 2]>,
    pub doors: Vec<RoomDoor>,
}

#[derive(Default)]
pub(super) struct DoorGeometry {
    pub barriers: BTreeMap<FloorKey, Vec<[DVec2; 2]>>,
    /// The presence of the registry suppresses the legacy geometry-free
    /// exterior passage. Absence deliberately preserves old frozen packs.
    pub exterior: Option<BTreeMap<FloorKey, Vec<DoorAperture>>>,
    pub wall_ranges: BTreeMap<String, std::ops::Range<usize>>,
}

struct Floor {
    key: FloorKey,
    height: f64,
    region: Region,
    core: Vec<(PassageKind, Polygon, usize)>,
}
impl Floor {
    fn cores_near(&self, kind: PassageKind, point: DVec2) -> impl Iterator<Item = &Polygon> {
        self.core
            .iter()
            .filter(move |(k, p, _)| *k == kind && p.gap(point) <= PORTAL_TOLERANCE)
            .map(|(_, p, _)| p)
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
pub(crate) struct DoorThreshold {
    span: [DVec2; 2],
    wall: usize,
    revealed: bool,
}
impl DoorThreshold {
    pub(crate) fn positions(self, radius: f64) -> [DVec2; 3] {
        let [a, b] = self.span;
        let center = (a + b) * 0.5;
        let offset = (b - a).normalize().perp() * (radius + 0.03);
        [center - offset, center, center + offset]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Connector {
    pub portals: [Foot; 2],
    pub kind: PassageKind,
    pub lift_center: Option<DVec2>,
    pub threshold: Option<DoorThreshold>,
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
    unavailable: usize,
    site_surface: Option<SiteSurface>,
    registered_exterior: Option<BTreeMap<FloorKey, Vec<DoorAperture>>>,
    exterior_wall_ranges: BTreeMap<String, std::ops::Range<usize>>,
}

impl WalkWorld {
    /// Fixtures or other author adapters can supply exact local metre geometry directly.
    pub fn new(dry_terrain: Terrain, site: WalkSite) -> Result<Self> {
        Self::with_doors(dry_terrain, site, DoorGeometry::default())
    }

    fn with_doors(dry_terrain: Terrain, site: WalkSite, mut doors: DoorGeometry) -> Result<Self> {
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
            unavailable: 0,
            site_surface: None,
            registered_exterior: doors.exterior,
            exterior_wall_ranges: doors.wall_ranges,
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
                        core.push((part.kind, Polygon::new(shape.clone())?, obstacles.len()));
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
            let barriers = doors.barriers.remove(&floor.key).unwrap_or_default();
            world.floors.push(Floor {
                key: floor.key,
                height: floor.height_m,
                region: Region::with_barriers(Some(floor.plate), obstacles, barriers)?,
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

    /// Read the public `entities.json`, `model.json`, and `network.json`
    /// (Wayfind graph/2) from the same campus generation as the scene.
    pub fn from_artifacts(scene: &Scene, entities: &str, model: &str, graph: &str) -> Result<Self> {
        let projection = CameraModel::from_scene(scene)?;
        let (site, doors) = super::release::walk_site(
            &projection,
            entities,
            model,
            graph,
            scene.manifest.doors.as_ref(),
        )?;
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
        let mut result = Self::with_doors(scene.overlay_walk_surface(bounds, &tiles), site, doors)?;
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

    // Validate the line of the published contact towards the chosen stance
    // without pretending the contact itself has room for a body. A physical
    // candidate and its subsequent join still use the ordinary full radius.
    pub(super) fn shares_origin_side(
        &self,
        from: Foot,
        origin: DVec2,
        radius: f64,
        max_slope: f64,
        step_m: f64,
    ) -> bool {
        const GUIDE_ROUNDING_M: f64 = 0.0015;
        let delta = origin - from.xy();
        let distance = delta.length();
        // Coordinates on the line itself may coincide with an exact shell
        // edge (or its last millimetre of rounding projection).
        let end = from.xy() + delta * (1. - (GUIDE_ROUNDING_M / distance).min(1.));
        if !self.region(from.layer).clear_origin_line(from.xy(), end) {
            return false;
        }
        if from.layer != 0 {
            return true;
        }
        let count = (from.xy().distance(end) / 0.01).ceil() as usize;
        let mut previous = from.position;
        for i in 1..=count {
            let point = from.xy().lerp(end, i as f64 / count as f64);
            let Some(z) = self.support(from.layer, point, 0., Some(previous.z)) else {
                return false;
            };
            if !self.represented_leg(previous, point, z, radius, max_slope, step_m) {
                return false;
            }
            previous = point.extend(z);
        }
        true
    }

    fn represented_leg(
        &self,
        from: DVec3,
        to: DVec2,
        z: f64,
        radius: f64,
        max_slope: f64,
        step_m: f64,
    ) -> bool {
        let Some(trace) = self
            .dry
            .walk_trace(from.truncate(), to, from.z, max_slope, step_m)
        else {
            return false;
        };
        (trace.start_z - from.z).abs() <= 0.000025
            && (trace.end_z - z).abs() <= 0.000025
            && match trace.step {
                Some(edge) => self.clear_landing(edge, from.z, radius, max_slope, step_m),
                None => (z - from.z).abs() <= max_slope * to.distance(from.truncate()) + 0.0018,
            }
    }

    fn clear_landing(
        &self,
        edge: StepEdge,
        near_z: f64,
        radius: f64,
        max_slope: f64,
        step_m: f64,
    ) -> bool {
        let depth = 0.22_f64.max(radius * 0.93);
        let [before, after] = [
            edge.point - edge.forward * depth,
            edge.point + edge.forward * depth,
        ];
        self.support(0, before, radius, Some(near_z)).is_some()
            && self.support(0, after, radius, Some(near_z)).is_some()
            && self
                .exterior
                .clamp_contact(before, after - before, radius)
                .distance(after)
                <= 0.00001
            && self
                .dry
                .tread_strip(edge, depth, radius, near_z, max_slope, step_m)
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
            (from.layer != 0
                || self.represented_leg(from.position, p, z, radius, max_slope, step_m))
            .then_some(Foot {
                layer: from.layer,
                position: p.extend(z),
            })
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
        let mut threshold = None;
        match c.kind {
            PassageKind::Door => {
                if (a.layer == 0) == (b.layer == 0)
                    || (a.position.z - b.position.z).abs() > 0.30
                    || a.xy().distance(b.xy()) > 0.35
                {
                    return None;
                }
                let (outer, inner) = if a.layer == 0 { (a, b) } else { (b, a) };
                if self.region(inner.layer).rim_gap(inner.xy()) > 0.25 {
                    return None;
                }
                if let Some(doors) = &self.registered_exterior {
                    let floor = &self.floors[inner.layer - 1];
                    let mut candidates = doors.get(&floor.key)?.iter().filter(|d| {
                        let center = d.center();
                        !d.closed
                            && (d.base_m - inner.position.z).abs() <= 0.01
                            && center.distance(inner.xy()) <= 0.031
                            && center.distance(outer.xy()) <= 0.031
                    });
                    let chosen = candidates.next()?;
                    let span = chosen.ends();
                    let revealed = chosen.reveal_m.is_some();
                    if candidates.next().is_some() {
                        return None;
                    }
                    let wall = self.exterior.portal_solid(
                        self.exterior_wall_ranges.get(&floor.key.building)?.clone(),
                        span,
                        revealed,
                    )?;
                    let checked = DoorThreshold {
                        span,
                        wall,
                        revealed,
                    };
                    self.threshold_path(checked, outer, inner, 0.24, 0.78, 0.18)?;
                    threshold = Some(checked);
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
            threshold,
        })
    }

    /// Both full-body stances, the exact aperture centre, and all boundaries
    /// of the same model. Only this typed lane may straddle the outdoor rim.
    pub(crate) fn threshold_path(
        &self,
        threshold: DoorThreshold,
        a: Foot,
        b: Foot,
        radius: f64,
        grade: f64,
        step: f64,
    ) -> Option<[Foot; 4]> {
        let (outer, inner) = if a.layer == 0 { (a, b) } else { (b, a) };
        let [outside, center, inside] = threshold.positions(radius);
        if !self.exterior.portal_sweep(
            Some(threshold.wall),
            threshold.span,
            threshold.revealed,
            outside,
            inside,
            radius,
        ) || !self.region(inner.layer).portal_sweep(
            None,
            threshold.span,
            threshold.revealed,
            outside,
            inside,
            radius,
        ) {
            return None;
        }
        let land_z = self.support(0, outside, radius, Some(outer.position.z))?;
        let lip_z = self
            .dry
            .height_between(center.to_array(), land_z - 0.35, land_z + 0.35)?;
        let floor =
            inside.extend(self.support(inner.layer, inside, radius, Some(inner.position.z))?);
        let farther_out = outside + (outside - center).normalize() * radius;
        if (lip_z - floor.z).abs() > step
            || !self
                .dry
                .dry_door_approach(farther_out, center, radius, lip_z, grade, step)
        {
            return None;
        }
        let mut path = [
            Foot {
                layer: 0,
                position: outside.extend(land_z),
            },
            Foot {
                layer: 0,
                position: center.extend(lip_z),
            },
            Foot {
                layer: inner.layer,
                position: center.extend(floor.z),
            },
            Foot {
                layer: inner.layer,
                position: floor,
            },
        ];
        if a.layer != 0 {
            path.reverse();
        }
        Some(path)
    }

    /// Refine a missed exit of a validated stair on the existing staging
    /// rings. The whole swept body must fit outside the unique active core
    /// and onto real full-radius floor support. No floor or origin moves.
    pub(super) fn refined_stair_exit(
        &self,
        portal: Foot,
        toward: DVec2,
        radius: f64,
        track_centre: DVec2,
    ) -> Option<Foot> {
        let floor = self.floors.get(portal.layer.checked_sub(1)?)?;
        let mut cores = floor.core.iter().filter(|(k, p, _)| {
            *k == PassageKind::Stairs
                && p.contains(track_centre)
                && p.gap(portal.xy()) <= PORTAL_TOLERANCE
        });
        let (_, _, core) = cores.next()?;
        if cores.next().is_some() {
            return None;
        }
        let direction = (toward - portal.xy()).normalize_or_zero();
        let angle = if direction.length_squared() > 0. {
            direction.to_angle()
        } else {
            0.
        };
        const DIVISIONS: u32 = 180;
        for reach in [radius + 0.02, radius + 0.10, radius + 0.20] {
            if reach > 0.44 + 1e-9 {
                continue;
            }
            for i in 0..DIVISIONS {
                let n = (i + 1) / 2;
                let sign = if i % 2 == 0 { -1. } else { 1. };
                let dir =
                    angle + sign * f64::from(n) * std::f64::consts::TAU / f64::from(DIVISIONS);
                let xy = portal.xy() + DVec2::from_angle(dir) * reach;
                if let Some(z) = self.support(portal.layer, xy, radius, Some(portal.position.z)) {
                    if floor
                        .region
                        .clear_stair_exit(portal.xy(), xy, radius, *core)
                    {
                        return Some(Foot {
                            layer: portal.layer,
                            position: xy.extend(z),
                        });
                    }
                }
            }
        }
        None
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

#[cfg(test)]
mod door_tests {
    use super::*;

    fn rectangle(x0: f64, y0: f64, x1: f64, y1: f64) -> WalkPolygon {
        WalkPolygon(vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]]])
    }

    fn exterior_fixture(
        span: [[f64; 2]; 2],
        closed: bool,
        void: bool,
        obstructed: bool,
    ) -> WalkWorld {
        let faces = |l, r| {
            let [a, b, c, d] = [[l, -2., 0.], [r, -2., 0.], [r, 0., 0.], [l, 0., 0.]];
            [[a, b, c], [a, c, d]]
        };
        let dry = Terrain::from_walk_source(
            (if void {
                vec![faces(-3., 0.09), faces(0.11, 3.)]
            } else {
                vec![faces(-3., 3.)]
            })
            .into_iter()
            .flatten()
            .map(|f| (f, 1)),
        );
        let key = FloorKey {
            building: "c/b".into(),
            level: 1,
        };
        let bid = key.building.clone();
        let building = rectangle(-2., 0., 2., 3.);
        let door = DoorAperture {
            id: "c/b/entrance/1/door".into(),
            building: bid.clone(),
            floor: "c/b/1".into(),
            level: 1,
            room: None,
            entrance: Some("c/b/entrance/1".into()),
            inferred: true,
            closed,
            anchor: [117., 31.],
            base_m: 0.,
            height_m: 2.08,
            leaves: 1,
            reveal_m: None,
            shell_setback_m: None,
            jamb_depths_m: None,
            hinge_at_end: false,
            span,
        };
        let conn = WalkConnection {
            from: WalkTarget {
                xy: [0., 0.],
                surface: WalkSurface::Outdoors,
            },
            to: WalkTarget {
                xy: [0., 0.],
                surface: WalkSurface::Floor(key.clone()),
            },
            kind: PassageKind::Door,
        };
        WalkWorld::with_doors(
            dry,
            WalkSite {
                walls: vec![building.clone()],
                floors: vec![WalkFloor {
                    key: key.clone(),
                    height_m: 0.,
                    plate: vec![building],
                    obstacles: if obstructed {
                        vec![rectangle(0.15, 0.03, 0.21, 0.08)]
                    } else {
                        vec![]
                    },
                    cores: vec![],
                }],
                connectors: vec![conn],
                ..Default::default()
            },
            DoorGeometry {
                exterior: Some(BTreeMap::from([(key, vec![door])])),
                wall_ranges: BTreeMap::from([(bid, 0..1)]),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    #[ignore = "needs a compiled door campus plus matching public model, entities, and graph"]
    fn actual_exterior_door_stances_have_an_explicit_held_or_passed_witness() {
        use std::{
            fs::{self, File},
            path::PathBuf,
        };
        let root = PathBuf::from(std::env::var_os("DOOR_TEST_CAMPUS").unwrap());
        let graph = PathBuf::from(std::env::var_os("DOOR_TEST_GRAPH").unwrap());
        let dir = root.join("twin");
        let manifest: crate::scene::Manifest =
            serde_json::from_reader(File::open(dir.join("manifest.json")).unwrap()).unwrap();
        let eager = manifest
            .eager
            .read(&mut File::open(dir.join(&manifest.pack)).unwrap())
            .unwrap();
        let scene = Scene::from_manifest(manifest, &eager).unwrap();
        let world = WalkWorld::from_artifacts(
            &scene,
            &fs::read_to_string(root.join("entities.json")).unwrap(),
            &fs::read_to_string(root.join("model.json")).unwrap(),
            &fs::read_to_string(graph).unwrap(),
        )
        .unwrap();
        let reg = scene.manifest.doors.as_ref().unwrap();
        for d in reg.apertures.iter().filter(|d| d.entrance.is_some()) {
            let key = FloorKey {
                building: d.building.clone(),
                level: d.level,
            };
            let layer = world.by_key.get(&key).copied().unwrap();
            let span = d.ends();
            let center = d.center();
            let finite = world.exterior.portal_solid(
                world.exterior_wall_ranges[&d.building].clone(),
                span,
                d.reveal_m.is_some(),
            );
            let shape = DoorThreshold {
                span,
                wall: finite.unwrap_or(0),
                revealed: d.reveal_m.is_some(),
            };
            let [outside, _, inside] = shape.positions(0.24);
            let raw = world.dry.height(center.to_array());
            let land = raw.and_then(|z| world.support(0, outside, 0.24, Some(z)));
            let lip = land.and_then(|z| {
                world
                    .dry
                    .height_between(center.to_array(), z - 0.35, z + 0.35)
            });
            let inner = world.support(layer, inside, 0.24, Some(d.base_m));
            let sweep_outer = finite.is_some()
                && world
                    .exterior
                    .portal_sweep(finite, span, shape.revealed, outside, inside, 0.24);
            let sweep_inner =
                world
                    .region(layer)
                    .portal_sweep(None, span, shape.revealed, outside, inside, 0.24);
            let dry = lip.is_some_and(|z| {
                world.dry.dry_door_approach(
                    outside + (outside - center).normalize() * 0.24,
                    center,
                    0.24,
                    z,
                    0.78,
                    0.18,
                )
            });
            let registered = world
                .connectors
                .iter()
                .any(|c| c.threshold.is_some_and(|other| other.span == span));
            println!(
                "{}",
                serde_json::json!({"door":d.id,"compiled":true,"passage":registered,
                "floor_base_m":d.base_m,"sample_top_m":raw,"outside_stance_m":land,"threshold_lip_m":lip,
                "inside_stance_m":inner,"nearest_supported_rise_m":lip.map(|z|(z-d.base_m).abs()),
                "whole_dry_approach":dry,"sweep_outer":sweep_outer,"sweep_inner":sweep_inner,
                "source_shell":finite.is_some(),"centre_m":center.to_array()})
            );
            if registered {
                assert!(
                    dry && sweep_outer
                        && sweep_inner
                        && inner.is_some()
                        && lip.is_some_and(|z| (z - d.base_m).abs() <= 0.18)
                );
            }
        }
    }

    #[test]
    fn registered_exterior_requires_dry_lane_and_both_exact_swept_stances() {
        let span = [[-0.45, 0.], [0.45, 0.]];
        let world = exterior_fixture(span, false, false, false);
        let c = world.connectors[0];
        let threshold = c.threshold.unwrap();
        let path = world
            .threshold_path(threshold, c.portals[0], c.portals[1], 0.24, 0.78, 0.18)
            .unwrap();
        assert_eq!(path[0].xy().to_array(), [0., -0.27]);
        assert_eq!(path[3].xy().to_array(), [0., 0.27]);
        assert!(world
            .threshold_path(threshold, c.portals[0], c.portals[1], 0.46, 0.78, 0.18)
            .is_none());
        for bad in [
            exterior_fixture(span, true, false, false),
            exterior_fixture(span, false, true, false),
            exterior_fixture(span, false, false, true),
            exterior_fixture([[-0.45, 0.007], [0.45, 0.007]], false, false, false),
        ] {
            assert_eq!(bad.usable_connections(), 0);
            assert_eq!(bad.withheld_connections(), 1);
        }
    }
}
