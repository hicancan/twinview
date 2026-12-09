//! Shared continuous-height walking camera and authored route execution.
mod geometry;
mod release;
mod start;
mod world;

pub use geometry::WalkPolygon;
pub use start::{PreparedWalkStart, WalkStart};
pub use world::{
    FloorKey, PassageKind, RoomDoor, WalkConnection, WalkCore, WalkFloor, WalkSite, WalkSurface,
    WalkTarget, WalkWorld,
};

use crate::{
    camera::{CameraLimits, CameraModel, CameraPose, CameraUpdate, Viewport},
    input::{first_person_weight_from_height, InputContext, InputFrame, MapAction},
    overlay::RoutePoint,
    scene::Camera,
};
use anyhow::{ensure, Context, Result};
use glam::{DQuat, DVec2, DVec3};
use serde::{Deserialize, Serialize};
use world::{Connector, Foot};

const FIXED_LIMIT: f64 = 1. / 120.;
const PATH_NEAR: f64 = 0.06;
const LINK_TOLERANCE: f64 = 0.12;
const MAX_FRAME_S: f64 = 0.20;
const MAX_TAP_M: f64 = 100.;
const HUMAN_STEP_LIMIT_M: f64 = 0.18;
const VIGNETTE_MAX: f64 = 0.10;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WalkSettings {
    pub eye_height_m: f64,
    pub map_height_m: f64,
    pub field_of_view_deg: f64,
    pub body_radius_m: f64,
    pub speed_m_s: f64,
    pub boost_m_s: f64,
    /// Enable WASD travel at every height without changing map gestures.
    pub air_navigation: bool,
    pub acceleration_m_s2: f64,
    pub braking_m_s2: f64,
    pub look_time_s: f64,
    pub maximum_grade: f64,
    pub maximum_step_m: f64,
    pub lift_speed_m_s: f64,
}
impl Default for WalkSettings {
    fn default() -> Self {
        Self {
            eye_height_m: 1.6,
            map_height_m: 14.,
            field_of_view_deg: 75.,
            body_radius_m: 0.24,
            speed_m_s: 1.5,
            boost_m_s: 3.0,
            air_navigation: false,
            acceleration_m_s2: 5.5,
            braking_m_s2: 8.,
            look_time_s: 0.085,
            maximum_grade: 0.78,
            maximum_step_m: HUMAN_STEP_LIMIT_M,
            lift_speed_m_s: 1.5,
        }
    }
}
impl WalkSettings {
    fn check(self) -> Result<()> {
        ensure!(
            (1.0..=2.3).contains(&self.eye_height_m)
                && (self.eye_height_m + 1. ..=40.).contains(&self.map_height_m)
                && (64. ..=90.).contains(&self.field_of_view_deg)
                && (0.14..=0.5).contains(&self.body_radius_m)
                && (0.5..=3.).contains(&self.speed_m_s)
                && (self.speed_m_s..=5.).contains(&self.boost_m_s)
                && (1. ..=15.).contains(&self.acceleration_m_s2)
                && (1. ..=20.).contains(&self.braking_m_s2)
                && (0.02..=0.30).contains(&self.look_time_s)
                && (0.25..=1.25).contains(&self.maximum_grade)
                && (0.05..=HUMAN_STEP_LIMIT_M).contains(&self.maximum_step_m)
                && (0.5..=3.).contains(&self.lift_speed_m_s),
            "invalid walking tuning"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", content = "via", rename_all = "camelCase")]
pub enum WalkProgress {
    #[default]
    Idle,
    Walking,
    Passage(PassageKind),
    Arrived,
    Blocked,
}

#[derive(Clone, Debug)]
pub struct GroundGuide {
    pub path: Vec<RoutePoint>,
    pub next_turn: Option<GuidePoint>,
    pub next_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuidePoint {
    pub position_m: [f64; 3],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkFrame {
    /// The sole camera to submit to the renderer.
    pub camera: Camera,
    /// Apply this pose on the next frame. Near ground the centre follows the feet.
    pub pose: CameraPose,
    pub support: Option<WalkSurface>,
    pub foot_m: Option<[f64; 3]>,
    /// Lens height above the physical foot, or orbit clearance without a stance.
    pub eye_over_support_m: f64,
    pub first_person_weight: f64,
    pub vignette: f32,
    pub progress: WalkProgress,
    pub next_turn: Option<GuidePoint>,
}

#[derive(Clone)]
struct Waypoint {
    point: RoutePoint,
    local: DVec2,
    layer: usize,
    height: Option<f64>,
}

struct Path {
    waypoints: Vec<Waypoint>,
    next: usize,
    failed_for_s: f64,
}

struct Transit {
    track: Vec<DVec3>,
    index: usize,
    current: DVec3,
    from_layer: usize,
    destination: Foot,
    kind: PassageKind,
}

#[derive(PartialEq, Eq)]
enum PassageAttempt {
    Approach,
    NoSafeLanding,
    Started,
}

pub struct WalkController {
    settings: WalkSettings,
    foot: Option<Foot>,
    velocity: DVec2,
    last_focus: Option<DVec2>,
    visual_support_z: Option<f64>,
    yaw_pending: f64,
    pitch_target: f64,
    pitch: f64,
    path: Option<Path>,
    transit: Option<Transit>,
    progress: WalkProgress,
    vignette: f64,
}

impl WalkController {
    pub fn new(settings: WalkSettings) -> Result<Self> {
        settings.check()?;
        Ok(Self {
            settings,
            foot: None,
            velocity: DVec2::ZERO,
            last_focus: None,
            visual_support_z: None,
            yaw_pending: 0.,
            pitch_target: 0.,
            pitch: 0.,
            path: None,
            transit: None,
            progress: WalkProgress::Idle,
            vignette: 0.,
        })
    }

    /// Initialize a recorded/start position on real support. Ordinary motion
    /// uses the height axis, `input`, `walk_to` and `follow`, not a mode setter.
    pub fn place(&mut self, world: &WalkWorld, target: &WalkTarget) -> Result<()> {
        let first = world
            .place(target, self.settings.body_radius_m)
            .context("walking start lacks dry or authored floor support")?;
        self.foot = Some(first);
        self.visual_support_z = Some(first.position.z);
        self.velocity = DVec2::ZERO;
        self.last_focus = None;
        self.yaw_pending = 0.;
        self.pitch = 0.;
        self.pitch_target = 0.;
        self.vignette = 0.;
        self.path = None;
        self.transit = None;
        self.progress = WalkProgress::Idle;
        Ok(())
    }

    /// Place the shared camera and physical body on authored dry/floor support
    /// in one operation. An unsupported start leaves the actor untouched.
    pub fn spawn_at(
        &mut self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        view: CameraPose,
        viewport: Viewport,
        limits: CameraLimits,
        target: &WalkTarget,
    ) -> Result<Option<CameraPose>> {
        if world.place(target, self.settings.body_radius_m).is_none() {
            return Ok(None);
        }
        let center = model.lng_lat(target.xy).context("spawn outside campus projection")?;
        let pose = model.pose_at_clearance(
            CameraPose { center, ..view },
            viewport,
            limits,
            self.settings.eye_height_m,
        )?;
        self.place(world, target)?;
        Ok(Some(pose))
    }

    pub fn current_surface(&self, world: &WalkWorld) -> Option<WalkSurface> {
        self.foot.map(|f| world.label(f.layer))
    }

    pub fn stop(&mut self) {
        self.path = None;
        if self.transit.is_none() {
            self.progress = WalkProgress::Idle;
        }
    }

    /// Take a short direct walk only on the active support, after checking
    /// the entire look-ahead against dry ground, boundaries and holes.
    pub fn walk_to(
        &mut self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        target: &WalkTarget,
    ) -> Result<bool> {
        let Some(foot) = self.foot else {
            return Ok(false);
        };
        if self.transit.is_some() || Some(foot.layer) != world.layer(&target.surface) {
            return Ok(false);
        }
        let end = DVec2::from_array(target.xy);
        let d = foot.xy().distance(end);
        if d > MAX_TAP_M || !world.can_stand(foot.layer, end, self.settings.body_radius_m) {
            return Ok(false);
        }
        let mut cursor = foot;
        let steps = (d / 0.08).ceil() as usize;
        for i in 1..=steps {
            let xy = foot.xy().lerp(end, i as f64 / steps as f64);
            let next = self.move_foot(world, cursor, xy - cursor.xy());
            if next.xy().distance(xy) > 0.015 {
                return Ok(false);
            }
            cursor = next;
        }
        let position = model
            .lng_lat(target.xy)
            .context("walking target outside projection")?;
        let point = match &target.surface {
            WalkSurface::Outdoors => RoutePoint::Ground(position),
            WalkSurface::Floor(key) => RoutePoint::Level {
                position,
                level: key.level,
                height_m: cursor.position.z as f32,
                building: Some(key.building.clone()),
            },
        };
        let start_position = model
            .lng_lat(foot.xy().to_array())
            .context("walking origin outside projection")?;
        let start = match &target.surface {
            WalkSurface::Outdoors => RoutePoint::Ground(start_position),
            WalkSurface::Floor(key) => RoutePoint::Level {
                position: start_position,
                level: key.level,
                height_m: foot.position.z as f32,
                building: Some(key.building.clone()),
            },
        };
        self.path = Some(Path {
            waypoints: vec![
                Waypoint {
                    point: start,
                    local: foot.xy(),
                    layer: foot.layer,
                    height: Some(foot.position.z),
                },
                Waypoint {
                    point,
                    local: end,
                    layer: foot.layer,
                    height: Some(cursor.position.z),
                },
            ],
            next: 1,
            failed_for_s: 0.,
        });
        self.progress = WalkProgress::Walking;
        Ok(true)
    }

    /// Accept a Wayfind route's existing `path`. All changes of support must
    /// coincide with usable authored connections; a route is not collision permission.
    pub fn follow(
        &mut self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        route: Vec<RoutePoint>,
    ) -> Result<()> {
        ensure!(
            self.transit.is_none(),
            "finish the current physical passage before replacing the route"
        );
        let waypoints = Self::bind_route(world, model, route)?;
        self.set_follow_path(waypoints);
        Ok(())
    }

    fn bind_route(
        world: &WalkWorld,
        model: &CameraModel<'_>,
        route: Vec<RoutePoint>,
    ) -> Result<Vec<Waypoint>> {
        ensure!(
            (2..=12_288).contains(&route.len()),
            "invalid walking path length"
        );
        let mut waypoints = Vec::with_capacity(route.len());
        for point in route {
            let (position, layer, height) = match &point {
                RoutePoint::Ground(position)
                | RoutePoint::Level {
                    position, level: 0, ..
                } => (*position, 0, None),
                RoutePoint::Level {
                    position,
                    level,
                    height_m,
                    building,
                } => {
                    let building = building
                        .clone()
                        .context("indoor route point has no building")?;
                    let key = WalkSurface::Floor(FloorKey {
                        building,
                        level: *level,
                    });
                    let layer = world.layer(&key).context("unknown walking route floor")?;
                    ensure!(
                        height_m.is_finite()
                            && world.floor_height(layer).is_some_and(|z| (z - f64::from(
                                *height_m
                            ))
                            .abs()
                                <= 0.015),
                        "walking route elevation differs from its authored floor"
                    );
                    (*position, layer, Some(f64::from(*height_m)))
                }
            };
            let local = DVec2::from_array(
                model
                    .local_xy(position)
                    .context("invalid walking route position")?,
            );
            waypoints.push(Waypoint {
                point,
                local,
                layer,
                height,
            });
        }
        for pair in waypoints.windows(2) {
            if pair[0].layer != pair[1].layer {
                ensure!(
                    Self::link(world, &pair[0], &pair[1]).is_some(),
                    "route changes floor away from a validated passage"
                );
            }
        }
        Ok(waypoints)
    }

    fn set_follow_path(&mut self, waypoints: Vec<Waypoint>) {
        self.path = Some(Path {
            waypoints,
            next: 0,
            failed_for_s: 0.,
        });
        self.progress = WalkProgress::Walking;
    }

    fn link(world: &WalkWorld, a: &Waypoint, b: &Waypoint) -> Option<Connector> {
        world
            .connectors
            .iter()
            .copied()
            .filter_map(|connector| {
                let [u, v] = connector.orientation(a.layer)?;
                let error = u.xy().distance(a.local).max(v.xy().distance(b.local));
                (v.layer == b.layer && error <= LINK_TOLERANCE).then_some((connector, error))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(c, _)| c)
    }

    pub fn guide(&self, world: &WalkWorld) -> Option<GroundGuide> {
        let path = self.path.as_ref()?;
        Some(GroundGuide {
            path: path.waypoints.iter().map(|p| p.point.clone()).collect(),
            next_turn: self.turn(world),
            next_index: path.next,
        })
    }

    fn turn(&self, world: &WalkWorld) -> Option<GuidePoint> {
        let path = self.path.as_ref()?;
        let foot = self.foot?;
        let start = path.next.min(path.waypoints.len() - 1);
        for i in start..path.waypoints.len() {
            let p = &path.waypoints[i];
            if p.layer != foot.layer {
                return None;
            }
            let before = if i == 0 {
                foot.xy()
            } else {
                path.waypoints[i - 1].local
            };
            let next = path.waypoints.get(i + 1);
            let angle_change = next.is_none_or(|next| {
                if next.layer != p.layer {
                    return true;
                }
                let left = (p.local - before).normalize_or_zero();
                let right = (next.local - p.local).normalize_or_zero();
                left.length_squared() > 0. && right.length_squared() > 0. && left.dot(right) < 0.94
            });
            if angle_change && p.local.distance(foot.xy()) > 0.12 {
                let z = world.surface_height(p.layer, p.local).or(p.height)?;
                return Some(GuidePoint {
                    position_m: p.local.extend(z).to_array(),
                });
            }
        }
        None
    }

    fn move_foot(&self, world: &WalkWorld, current: Foot, delta: DVec2) -> Foot {
        world.move_foot(
            current,
            delta,
            self.settings.body_radius_m,
            self.settings.maximum_grade,
            self.settings.maximum_step_m,
        )
    }

    fn start_passage(&mut self, world: &WalkWorld, c: Connector, exit_heading: DVec2) -> bool {
        self.try_passage(world, c, exit_heading) == PassageAttempt::Started
    }

    fn try_passage(
        &mut self,
        world: &WalkWorld,
        c: Connector,
        exit_heading: DVec2,
    ) -> PassageAttempt {
        let Some(foot) = self.foot else {
            return PassageAttempt::Approach;
        };
        let Some([a, b]) = c.orientation(foot.layer) else {
            return PassageAttempt::Approach;
        };
        if a.xy().distance(foot.xy()) > self.settings.body_radius_m + 0.22 {
            return PassageAttempt::Approach;
        }
        let radius = self.settings.body_radius_m;
        let reachable = |entry: Foot| {
            entry.xy().distance(foot.xy()) <= 0.18
                && self
                    .move_foot(world, foot, entry.xy() - foot.xy())
                    .xy()
                    .distance(entry.xy())
                    <= 0.022
        };
        let (destination, track) = if let Some(threshold) = c.threshold {
            let Some([entry, near, far, destination]) = world.threshold_path(
                threshold,
                a,
                b,
                radius,
                self.settings.maximum_grade,
                self.settings.maximum_step_m,
            ) else {
                return PassageAttempt::NoSafeLanding;
            };
            if !reachable(entry) {
                return PassageAttempt::Approach;
            }
            (
                destination,
                vec![
                    entry.position,
                    near.position,
                    far.position,
                    destination.position,
                ],
            )
        } else {
            let Some(entry) = world.stage(a, foot.xy(), radius) else {
                return PassageAttempt::Approach;
            };
            if !reachable(entry) {
                return PassageAttempt::Approach;
            }
            let Some(destination) = world.stage(b, exit_heading, radius).or_else(|| {
                if c.kind != PassageKind::Stairs {
                    return None;
                }
                world.refined_stair_exit(b, exit_heading, radius, c.lift_center?)
            }) else {
                return if c.kind == PassageKind::Stairs {
                    PassageAttempt::NoSafeLanding
                } else {
                    PassageAttempt::Approach
                };
            };
            let mut track = vec![entry.position, a.position];
            if let Some(center) = c.lift_center {
                if c.kind == PassageKind::Lift {
                    track.extend([center.extend(a.position.z), center.extend(b.position.z)]);
                } else {
                    track.push(center.extend((a.position.z + b.position.z) * 0.5));
                }
            }
            track.extend([b.position, destination.position]);
            (destination, track)
        };
        self.transit = Some(Transit {
            track,
            index: 0,
            current: foot.position,
            from_layer: foot.layer,
            destination,
            kind: c.kind,
        });
        self.velocity = DVec2::ZERO;
        self.progress = WalkProgress::Passage(c.kind);
        PassageAttempt::Started
    }

    fn advance_passage(&mut self, dt: f64) {
        let Some(t) = self.transit.as_mut() else {
            return;
        };
        let mut time = dt;
        while let Some(&next) = t.track.get(t.index) {
            let d = next.distance(t.current);
            if d < 1e-6 {
                t.index += 1;
                continue;
            }
            let speed = if t.kind == PassageKind::Lift
                && (next.truncate() - t.current.truncate()).length() < 1e-5
            {
                self.settings.lift_speed_m_s
            } else if t.kind == PassageKind::Stairs {
                self.settings.speed_m_s * 0.65
            } else {
                self.settings.speed_m_s
            };
            let finish = d / speed;
            if time < finish {
                t.current = t.current.lerp(next, time / finish);
                break;
            }
            t.current = next;
            t.index += 1;
            time -= finish;
        }
        let done = t.index >= t.track.len();
        self.foot = Some(if done {
            t.destination
        } else {
            Foot {
                position: t.current,
                layer: t.from_layer,
            }
        });
        if done {
            self.transit = None;
            self.progress = if self.path.is_some() {
                WalkProgress::Walking
            } else {
                WalkProgress::Idle
            };
        }
    }

    fn requested_floor(&mut self, world: &WalkWorld, step: i8) {
        let Some(current) = self.foot else {
            return;
        };
        let WalkSurface::Floor(active) = world.label(current.layer) else {
            return;
        };
        let mut candidates = world
            .connectors
            .iter()
            .copied()
            .filter_map(|c| {
                if !matches!(c.kind, PassageKind::Stairs | PassageKind::Lift) {
                    return None;
                }
                let [a, b] = c.orientation(current.layer)?;
                let WalkSurface::Floor(other) = world.label(b.layer) else {
                    return None;
                };
                let change = other.level - active.level;
                (change.signum() == i32::from(step.signum())).then_some((
                    c,
                    change.abs(),
                    a.xy().distance(current.xy()),
                    b.xy() + (b.xy() - a.xy()),
                ))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        for (c, _, _, exit) in candidates {
            if self.start_passage(world, c, exit) {
                self.path = None;
                break;
            }
        }
    }

    fn entering_passage(&mut self, world: &WalkWorld, from: Foot, heading: DVec2) -> bool {
        let mut choices = world.connectors.iter().copied().filter_map(|c| {
            if !matches!(c.kind, PassageKind::Door | PassageKind::Stairs) {
                return None;
            }
            let [a, b] = c.orientation(from.layer)?;
            let offset = a.xy() - from.xy();
            (offset.length() <= self.settings.body_radius_m + 0.11
                && heading.dot(offset.normalize_or_zero()) > 0.86)
                .then_some((c, b.xy() + heading))
        });
        let Some((connector, exit)) = choices.next() else {
            return false;
        };
        // Do not guess between two directions from a shared stair landing.
        choices.next().is_none() && self.start_passage(world, connector, exit)
    }

    fn auto_direction(&mut self, world: &WalkWorld) -> Option<DVec2> {
        let foot = self.foot?;
        for _ in 0..64 {
            let path = self.path.as_ref()?;
            let Some(point) = path.waypoints.get(path.next) else {
                self.path = None;
                self.progress = WalkProgress::Arrived;
                return None;
            };
            let (index, layer, local) = (path.next, point.layer, point.local);
            if layer != foot.layer {
                self.path = None;
                self.progress = WalkProgress::Blocked;
                return None;
            }
            let next = path.waypoints.get(index + 1);
            if let Some(next) = next.filter(|next| next.layer != layer) {
                let c = Self::link(world, point, next)?;
                let [a, b] = c.orientation(layer)?;
                let heading = path
                    .waypoints
                    .get(index + 2)
                    .filter(|p| p.layer == b.layer)
                    .map_or(b.xy() + (b.xy() - a.xy()), |p| p.local);
                // When the destination is the source of the next typed
                // crossing, keep it to enter that crossing from this landing.
                // The guide and passage geometry are otherwise unmodified.
                let transfers_again = path
                    .waypoints
                    .get(index + 2)
                    .is_some_and(|p| p.layer != b.layer);
                match self.try_passage(world, c, heading) {
                    PassageAttempt::Started => {
                        self.path.as_mut().unwrap().next =
                            index + if transfers_again { 1 } else { 2 };
                        return Some(DVec2::ZERO);
                    }
                    PassageAttempt::NoSafeLanding => {
                        // Do not repeat a proven unsafe threshold/landing at
                        // every physics substep after reaching the entry.
                        self.path = None;
                        self.progress = WalkProgress::Blocked;
                        return None;
                    }
                    PassageAttempt::Approach => {}
                }
                let radius = self.settings.body_radius_m;
                let anchor = if let Some(threshold) = c.threshold {
                    threshold.positions(radius)[if a.layer == 0 { 0 } else { 2 }]
                } else {
                    world.stage(a, foot.xy(), radius)?.xy()
                };
                return Some(anchor - foot.xy());
            }
            let offset = local - foot.xy();
            let near = if !world.can_stand(layer, local, self.settings.body_radius_m) {
                // Route contacts on walls are reached from outside the wall.
                self.settings.body_radius_m + if index == 0 { 0.12 } else { 0.04 }
            } else {
                PATH_NEAR
            };
            if offset.length() > near {
                return Some(offset);
            }
            self.path.as_mut().unwrap().next += 1;
        }
        Some(DVec2::ZERO)
    }

    fn navigation_speed(&self, clearance_m: f64, boost: bool) -> f64 {
        let base = if boost { self.settings.boost_m_s } else { self.settings.speed_m_s };
        if !self.settings.air_navigation {
            return base;
        }
        // Smooth, monotonic and bounded: full walking precision at eye
        // height, roughly 45 m/s at 500 m (before sprint multiplier).
        let height = (clearance_m - self.settings.eye_height_m).max(0.);
        (base * (1. + 0.06 * height * height / (height + 8.))).min(90.)
    }

    fn velocity_toward(&self, desired: DVec2, altitude: f64, boost: bool, dt: f64) -> DVec2 {
        let rate = if desired.length() > self.velocity.length() {
            self.settings.acceleration_m_s2
        } else {
            self.settings.braking_m_s2
        };
        let base = self.navigation_speed(self.settings.eye_height_m, boost);
        let scale = self.navigation_speed(altitude, boost) / base;
        self.velocity + (desired - self.velocity).clamp_length_max(rate * scale * dt)
    }

    fn height(&self, model: &CameraModel<'_>, camera: &Camera, pose: CameraPose) -> f64 {
        // Derive the orbit height from zoom, then apply that physical clearance
        // over the active support, including a floor below exterior grade.
        (f64::from(camera.position[2]) - model.ground_height(pose.center).unwrap_or(0.))
            .max(self.settings.eye_height_m)
    }

    /// Sample the continuous height for H2 before it recognizes this frame.
    pub fn input_context(
        &self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
    ) -> Result<InputContext> {
        let camera = model.scene_camera(&pose, viewport)?;
        let foot = self.foot.or_else(|| {
            world.place(
                &WalkTarget {
                    xy: model.local_xy(pose.center)?,
                    surface: WalkSurface::Outdoors,
                },
                self.settings.body_radius_m,
            )
        });
        let height = self.height(model, &camera, pose);
        Ok(InputContext {
            viewport: [viewport.width, viewport.height],
            bearing: pose.bearing,
            first_person_weight: foot.map_or(0., |_| {
                first_person_weight_from_height(
                    height,
                    self.settings.eye_height_m,
                    self.settings.map_height_m,
                )
            }),
        })
    }

    /// Consume a normalized H2 frame once. Look is in degrees per frame, not
    /// degrees per second. H2's walk axes are already height weighted.
    pub fn input(
        &mut self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        mut pose: CameraPose,
        viewport: Viewport,
        limits: CameraLimits,
        frame: &InputFrame,
        elapsed_s: f64,
    ) -> Result<WalkFrame> {
        ensure!(
            elapsed_s.is_finite() && elapsed_s >= 0.,
            "invalid walking frame time"
        );
        let dt = elapsed_s.min(MAX_FRAME_S);
        let radius = self.settings.body_radius_m;
        let incoming = DVec2::from_array(model.local_xy(pose.center)
            .context("invalid walking camera centre")?);
        if self.last_focus.is_some_and(|last| last.distance(incoming) > 1e-5) {
            self.foot = None;
            self.visual_support_z = None;
            self.velocity = DVec2::ZERO;
            self.transit = None;
            self.stop();
        }
        let map_before = model.scene_camera(&pose, viewport)?;
        let previous_height = self.height(model, &map_before, pose);
        let prior_blend = self.foot.map_or(0., |_| {
            first_person_weight_from_height(
                previous_height,
                self.settings.eye_height_m,
                self.settings.map_height_m,
            )
        });
        for action in &frame.map {
            let MapAction::Transform {
                zoom_delta,
                bearing_delta,
                pitch_delta,
                ..
            } = *action
            else {
                continue;
            };
            if prior_blend > 0. && self.foot.is_some() {
                // At close focus the real foot anchor cannot be pulled through
                // walls by an optical zoom anchor.
                pose = pose.updated(
                    CameraUpdate {
                        zoom: Some(pose.zoom + zoom_delta),
                        bearing: Some(pose.bearing + bearing_delta),
                        pitch: Some(pose.pitch + pitch_delta),
                        ..CameraUpdate::default()
                    },
                    limits,
                )?;
            } else {
                pose = action.clone().apply(model, &pose, viewport, limits)?;
            }
        }
        let map_xy = DVec2::from_array(
            model
                .local_xy(pose.center)
                .context("invalid walking camera centre")?,
        );
        // The yielded pose already follows the foot. A host's independently
        // changed centre (jump or flight sample) cannot inherit the old
        // stance and pull its requested camera back through a building.
        if self.foot.is_some_and(|foot| foot.xy().distance(map_xy) > 0.20) {
            self.foot = None;
            self.visual_support_z = None;
            self.velocity = DVec2::ZERO;
            self.transit = None;
            self.stop();
        }
        let mut basis_camera = model.scene_camera(&pose, viewport)?;
        let mut travel = DVec2::from_array(frame.travel_axis);
        if !travel.is_finite() || !self.settings.air_navigation {
            travel = DVec2::ZERO;
        }
        travel = travel.clamp_length_max(1.);
        let altitude = self.height(model, &basis_camera, pose);
        let airborne = self.settings.air_navigation && altitude >= self.settings.map_height_m;
        if airborne {
            let rot = DQuat::from_array(basis_camera.quaternion.map(f64::from));
            let right = (rot * DVec3::X).truncate().normalize_or_zero();
            let desired = (travel.x * right + travel.y * right.perp())
                * self.navigation_speed(altitude, frame.walk.boost);
            let steps = (dt / FIXED_LIMIT).ceil() as usize;
            let mut cursor = map_xy;
            for _ in 0..steps {
                let step = dt / steps as f64;
                let requested = self.velocity_toward(desired, altitude, frame.walk.boost, step);
                let next = cursor + requested * step;
                if model.ground_height_local(next.to_array()).is_none() {
                    self.velocity = DVec2::ZERO;
                    break;
                }
                cursor = next;
                self.velocity = requested;
            }
            if cursor != map_xy {
                pose.center = model.lng_lat(cursor.to_array())
                    .context("air navigation left campus projection")?;
                basis_camera = model.scene_camera(&pose, viewport)?;
            }
            self.foot = None;
            self.visual_support_z = None;
            self.transit = None;
            self.stop();
        }
        let mut weight = first_person_weight_from_height(
            self.height(model, &basis_camera, pose),
            self.settings.eye_height_m,
            self.settings.map_height_m,
        );
        if self.foot.is_none() && weight > 0. {
            let point = WalkTarget {
                xy: map_xy.to_array(),
                surface: WalkSurface::Outdoors,
            };
            self.foot = world.place(&point, radius);
            self.visual_support_z = self.foot.map(|f| f.position.z);
        }
        if self.foot.is_none() {
            weight = 0.;
        }
        let seconds = 1. - (-dt / self.settings.look_time_s).exp();
        let walk = frame.walk;
        let mut manual = DVec2::from_array(walk.move_axis);
        if !manual.is_finite() {
            manual = DVec2::ZERO;
        }
        manual = manual.clamp_length_max(1.);
        if let Some(foot) = self.foot.filter(|_| weight > 0.) {
            let [right, up] = walk.look_degrees;
            if right.is_finite() {
                self.yaw_pending = (self.yaw_pending + right).clamp(-180., 180.);
            }
            if up.is_finite() {
                self.pitch_target = (self.pitch_target + up).clamp(-78., 78.);
            }
            let yaw = self.yaw_pending * seconds;
            self.yaw_pending -= yaw;
            self.pitch += (self.pitch_target - self.pitch) * seconds;
            pose = pose.steer(yaw, 0., limits)?;
            if self.transit.is_none() {
                if manual.length_squared() > 0.0036 {
                    self.stop();
                }
                if walk.floor_step != 0 {
                    self.requested_floor(world, walk.floor_step);
                }
                if let Some(px) = walk.ground_tap {
                    let (view, _) = self.camera(world, model, pose, viewport, Some(foot))?;
                    if let Some((o, d)) = model.local_ray(&view, viewport, px) {
                        if let Some(t) = world.target_on_ray(
                            foot.layer,
                            DVec3::from_array(o),
                            DVec3::from_array(d),
                            MAX_TAP_M,
                        ) {
                            let _ = self.walk_to(world, model, &t)?;
                        }
                    }
                }
            }
            let rot = DQuat::from_array(
                model
                    .scene_camera(&pose, viewport)?
                    .quaternion
                    .map(f64::from),
            );
            let right = (rot * DVec3::X).truncate().normalize_or_zero();
            let forward = right.perp();
            // The recognizer's near-ground walk already includes WASD.
            // Select the unweighted intent only when it is stronger; don't
            // add it again and accelerate diagonally.
            let manual = if travel.length_squared() > manual.length_squared() {
                travel
            } else {
                manual
            };
            let held = right * manual.x + forward * manual.y;
            let speed = self.navigation_speed(
                if self.settings.air_navigation { altitude } else { self.settings.eye_height_m },
                walk.boost,
            );
            let steps = (dt / FIXED_LIMIT).ceil() as usize;
            for _ in 0..steps {
                let dt = dt / steps as f64;
                if self.transit.is_some() {
                    self.advance_passage(dt);
                    continue;
                }
                let current = self.foot.unwrap();
                let auto = self.auto_direction(world);
                if self.transit.is_some() {
                    continue;
                }
                let desired = if let Some(aim) = auto {
                    aim.normalize_or_zero() * (weight * speed).min(aim.length() / dt)
                } else {
                    held * speed
                };
                let requested = self.velocity_toward(desired, altitude, walk.boost, dt);
                let next = self.move_foot(world, current, requested * dt);
                let displacement = next.xy() - current.xy();
                self.velocity = displacement / dt;
                self.foot = Some(next);
                if auto.is_none()
                    && held.length_squared() > 0.08
                    && displacement.dot(held.normalize_or_zero()) < requested.length() * dt * 0.42
                    && self.entering_passage(world, next, held.normalize_or_zero())
                {
                    continue;
                }
                if let Some(path) = self.path.as_mut() {
                    let advanced = auto
                        .is_some_and(|aim| aim.length() - (aim - displacement).length() > 0.00025);
                    if !advanced {
                        path.failed_for_s += dt;
                        if path.failed_for_s > 0.80 {
                            self.path = None;
                            self.progress = WalkProgress::Blocked;
                        }
                    } else {
                        path.failed_for_s = 0.;
                    }
                }
            }
        } else {
            if !airborne {
                self.velocity = DVec2::ZERO;
            }
            self.yaw_pending = 0.;
        }

        let foot = self.foot;
        if let Some(foot) = foot.filter(|_| weight > 0.) {
            pose.center = model
                .lng_lat(foot.xy().to_array())
                .context("walking camera left projection")?;
            let old = self.visual_support_z.unwrap_or(foot.position.z);
            self.visual_support_z =
                Some(old + (foot.position.z - old) * (1. - (-dt / 0.055).exp()));
        }
        let (camera, weight) = self.camera(world, model, pose, viewport, foot)?;
        let height = foot.map_or_else(
            || self.height(model, &camera, pose),
            |foot| f64::from(camera.position[2]) - foot.position.z,
        );
        let speed = self.velocity.length();
        let fast = ((speed - self.settings.speed_m_s)
            / (self.settings.boost_m_s - self.settings.speed_m_s).max(0.01))
        .clamp(0., 1.);
        let vignette = VIGNETTE_MAX * weight * fast;
        self.vignette += (vignette - self.vignette) * (1. - (-dt / 0.15).exp());
        self.last_focus = model.local_xy(pose.center).map(DVec2::from_array);
        Ok(WalkFrame {
            camera,
            pose,
            support: foot.map(|f| world.label(f.layer)),
            foot_m: foot.map(|f| f.position.to_array()),
            eye_over_support_m: height,
            first_person_weight: weight,
            vignette: self.vignette as f32,
            progress: self.progress,
            next_turn: self.turn(world),
        })
    }

    fn camera(
        &self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
        foot: Option<Foot>,
    ) -> Result<(Camera, f64)> {
        self.camera_with_support(world, model, pose, viewport, foot, self.visual_support_z)
    }

    fn camera_with_support(
        &self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
        foot: Option<Foot>,
        visual_support_z: Option<f64>,
    ) -> Result<(Camera, f64)> {
        let mut view = model.scene_camera(&pose, viewport)?;
        let origin = DVec3::from_array(view.position.map(f64::from));
        let height = self.height(model, &view, pose);
        let Some(foot) = foot else {
            if height < self.settings.map_height_m {
                let xy = DVec2::from_array(
                    model
                        .local_xy(pose.center)
                        .context("invalid walking focus")?,
                );
                let target = xy.extend(model.ground_height(pose.center).unwrap_or(0.));
                let d = origin - target;
                view.position = (target + d * (self.settings.map_height_m / d.z.max(1e-5)))
                    .to_array()
                    .map(|v| v as f32);
            }
            Self::terrain_clearance(&mut view, self.settings.eye_height_m, |xy| {
                model.ground_height_local(xy)
            });
            return Ok((view, 0.));
        };
        let w = first_person_weight_from_height(
            height,
            self.settings.eye_height_m,
            self.settings.map_height_m,
        );
        // Smooth the view only during the blend. At walking height the
        // camera stands on the same physical support as the body, on the
        // first frame of a step as well as over level ground.
        let support = foot.position.z;
        let surface = support + (visual_support_z.unwrap_or(support) - support) * (1. - w);
        let orbital = DQuat::from_array(view.quaternion.map(f64::from)).normalize();
        let facing = orbital * DQuat::from_rotation_x((90. + self.pitch - pose.pitch).to_radians());
        let orbit_xy = origin.truncate().lerp(foot.xy(), w);
        let datum = model.ground_height(pose.center).unwrap_or(0.);
        let blended_surface = datum + (surface - datum) * w;
        view.position = orbit_xy
            .extend(blended_surface + height)
            .to_array()
            .map(|v| v as f32);
        view.quaternion = orbital
            .slerp(facing, w)
            .normalize()
            .to_array()
            .map(|v| v as f32);
        view.fov_v_deg =
            (f64::from(view.fov_v_deg) * (1. - w) + self.settings.field_of_view_deg * w) as f32;
        view.far_m = Camera::DEFAULT_FAR_M + (view.far_m - Camera::DEFAULT_FAR_M) * (1. - w as f32);
        view.center_offset = view.center_offset.map(|x| x * (1. - w as f32));
        if foot.layer == 0 && w < 1. {
            // A partially orbital lens is not over the foot. Blend its
            // clearance datum at the lens XY too, so the independent orbit
            // terrain cannot push up a grounded eye or jump at landing.
            Self::terrain_clearance(&mut view, self.settings.eye_height_m, |xy| {
                let orbit = model.ground_height_local(xy);
                if w == 0. {
                    return orbit;
                }
                // Follow the same sheet as the foot (e.g. under a bridge),
                // never the highest surface with that projected XY.
                let dry = world.surface_height_near(foot, DVec2::from_array(xy));
                match (orbit, dry) {
                    (Some(orbit), Some(dry)) => Some(orbit + (dry - orbit) * w),
                    _ => orbit.or(dry),
                }
            });
        }
        view.check()?;
        Ok((view, w))
    }
    // At oblique angles the lens is not above its ground anchor. Sample the
    // appropriate surface at its true XY, including the uphill case.
    fn terrain_clearance(
        view: &mut Camera,
        clearance: f64,
        ground_at: impl FnOnce([f64; 2]) -> Option<f64>,
    ) {
        let [x, y, z] = view.position;
        if let Some(ground) = ground_at([x.into(), y.into()]) {
            view.position[2] = z.max((ground + clearance) as f32);
        }
    }

}
