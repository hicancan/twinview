//! Preparation for an explicitly requested view/route start. Ordinary follow
//! continues from the physical foot; it never calls this placement path.
use super::{
    Camera, CameraModel, CameraPose, Foot, RoutePoint, Viewport, WalkController, WalkSurface,
    WalkTarget, WalkWorld, Waypoint,
};
use anyhow::{Context, Result};
use glam::DVec2;
use serde::Serialize;

const MAX_ORIGIN_OFFSET: f64 = 0.36;
const SEARCH_M: f64 = 0.005;
const ZERO_XY_M: f64 = 0.0001;
const JOINS_AHEAD_M: f64 = 0.06;
const LANDING_MATCH_M: f64 = 0.001;
const PORTAL_DIRECTIONS: u32 = 24;

/// The actual result of an explicit route-start placement.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkStart {
    pub requested: [f64; 2],
    pub position: [f64; 2],
    pub height_m: f64,
    pub support: WalkSurface,
    pub offset_m: f64,
}

/// One prospective start, without moving the camera or its physical body.
pub struct PreparedWalkStart {
    start: WalkStart,
    foot: Foot,
    guide: Vec<Waypoint>,
}
impl PreparedWalkStart {
    pub fn start(&self) -> &WalkStart {
        &self.start
    }
}

impl WalkController {
    /// Resolve the existing first guide point on its own layer. A threshold
    /// can be approached from the original path, but cannot become a wall cut.
    /// Finish any current passage before preparing a new view movement.
    pub fn prepare_following(
        &self,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        path: Vec<RoutePoint>,
    ) -> Result<Option<PreparedWalkStart>> {
        if self.transit.is_some() {
            return Ok(None);
        }
        let guide = Self::bind_route(world, model, path)?;
        let Some(foot) = self.start_foot(world, &guide) else {
            return Ok(None);
        };
        let first = &guide[0];
        let requested = match first.point {
            RoutePoint::Ground(position) | RoutePoint::Level { position, .. } => position,
        };
        let position = model
            .lng_lat(foot.xy().to_array())
            .context("walking start left campus projection")?;
        let start = WalkStart {
            requested,
            position,
            height_m: foot.position.z,
            support: world.label(foot.layer),
            offset_m: foot.xy().distance(first.local),
        };
        Ok(Some(PreparedWalkStart { start, foot, guide }))
    }

    /// Render a transition sample without changing support, route, input or
    /// floor. On a different target floor retain safe orbit optics until landing.
    pub fn preview_following(
        &self,
        prepared: &PreparedWalkStart,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
    ) -> Result<Camera> {
        let layer = world.layer(&prepared.start.support);
        let foot = layer
            .filter(|&layer| self.foot.map_or(layer == 0, |f| f.layer == layer))
            .and_then(|_| {
                let xy = model.local_xy(pose.center)?;
                world.place(
                    &WalkTarget {
                        xy,
                        surface: prepared.start.support.clone(),
                    },
                    self.settings.body_radius_m,
                )
            });
        self.camera_with_support(world, model, pose, viewport, foot, None)
            .map(|(camera, _)| camera)
    }

    /// Complete the explicit camera movement once. No contact or route is
    /// changed when streamed support or the final camera stops matching.
    pub fn land_following(
        &mut self,
        prepared: PreparedWalkStart,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
    ) -> Result<bool> {
        self.land_following_with(prepared, world, model, pose, viewport, |_| Ok(()))
    }

    pub(crate) fn land_following_with(
        &mut self,
        prepared: PreparedWalkStart,
        world: &WalkWorld,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
        install_guide: impl FnOnce(super::GroundGuide) -> Result<()>,
    ) -> Result<bool> {
        let expected = prepared.foot;
        let at = DVec2::from_array(
            model
                .local_xy(pose.center)
                .context("invalid route-start view")?,
        );
        let view = model.scene_camera(&pose, viewport)?;
        if self.transit.is_some()
            || at.distance(expected.xy()) > LANDING_MATCH_M
            || self.height(model, &view, pose) >= self.settings.map_height_m
        {
            return Ok(false);
        }
        let raw: Vec<_> = prepared.guide.into_iter().map(|p| p.point).collect();
        let Ok(guide) = Self::bind_route(world, model, raw.clone()) else {
            return Ok(false);
        };
        let Some(foot) = self.start_foot(world, &guide) else {
            return Ok(false);
        };
        if world.label(foot.layer) != prepared.start.support
            || foot.position.distance(expected.position) > LANDING_MATCH_M
        {
            return Ok(false);
        }
        install_guide(super::GroundGuide {
            path: raw,
            next_index: 0,
            next_turn: None,
        })?;
        self.foot = Some(foot);
        // This relocation was explicitly landed and checked against the
        // supplied pose. Do not treat it as a later external camera jump.
        self.last_focus = Some(at);
        self.visual_support_z = Some(foot.position.z);
        self.velocity = DVec2::ZERO;
        self.yaw_pending = 0.;
        self.set_follow_path(guide);
        Ok(true)
    }

    fn start_foot(&self, world: &WalkWorld, guide: &[Waypoint]) -> Option<Foot> {
        let [first, rest @ ..] = guide else {
            return None;
        };
        let radius = self.settings.body_radius_m;
        let limit = MAX_ORIGIN_OFFSET.min(radius + 0.12);
        let layer = first.layer;
        let surface = world.label(layer);

        let place = |xy: DVec2| {
            world.place(
                &WalkTarget {
                    xy: xy.to_array(),
                    surface: surface.clone(),
                },
                radius,
            )
        };
        // Never skip a real turn or transfer in order to obtain more room.
        let sample = rest
            .iter()
            .find(|p| p.layer != layer || p.local.distance(first.local) > ZERO_XY_M)?;
        if let Some(exact) = place(first.local) {
            return Some(exact);
        }
        let same_side = |f: Foot| {
            world.shares_origin_side(
                f,
                first.local,
                radius,
                self.settings.maximum_grade,
                self.settings.maximum_step_m,
            )
        };
        let steps = (limit / SEARCH_M).ceil() as u32;
        if sample.layer == layer {
            let delta = sample.local - first.local;
            let dir = delta.normalize();
            let bound = limit.min(delta.length());
            let try_at = |d: f64| {
                let foot = place(first.local + dir * d)?;
                let reach = (delta.length() - d).min(JOINS_AHEAD_M);
                (reach > ZERO_XY_M
                    && same_side(foot)
                    && self.local_join(world, foot, foot.xy() + dir * reach))
                .then_some(foot)
            };
            let mut previous = 0.;
            for i in 1..=steps {
                let d = (f64::from(i) * SEARCH_M).min(bound);
                if let Some(mut earliest) = try_at(d) {
                    let (mut low, mut high) = (previous, d);
                    // Preserve the known valid side to about 0.08 mm.
                    for _ in 0..6 {
                        let mid = (low + high) * 0.5;
                        if let Some(closer) = try_at(mid) {
                            high = mid;
                            earliest = closer;
                        } else {
                            low = mid;
                        }
                    }
                    return Some(earliest);
                }
                if d == bound {
                    break;
                }
                previous = d;
            }
            return None;
        }

        // An actual typed passage can begin at an XY-coincident threshold.
        // Choose only a same-layer stance that can reach its real entry stage.
        let pair = [first, sample];
        let c = Self::link(world, pair[0], pair[1])?;
        let [portal, _] = c.orientation(layer)?;
        for i in 1..=steps {
            let d = (f64::from(i) * SEARCH_M).min(limit);
            for n in 0..PORTAL_DIRECTIONS {
                let angle = std::f64::consts::TAU * f64::from(n) / f64::from(PORTAL_DIRECTIONS);
                let Some(foot) = place(first.local + DVec2::from_angle(angle) * d) else {
                    continue;
                };
                let Some(entry) = world.stage(portal, foot.xy(), radius) else {
                    continue;
                };
                if same_side(foot)
                    && foot.xy().distance(entry.xy()) <= 0.18
                    && self.local_join(world, foot, entry.xy())
                {
                    return Some(foot);
                }
            }
        }
        None
    }

    // Reuse the existing full-radius physical validator on every short
    // substep. This is a witness for the initial join, not a new/revised route.
    fn local_join(&self, world: &WalkWorld, from: Foot, end: DVec2) -> bool {
        let mut cursor = from;
        let count = (from.xy().distance(end) / 0.01).ceil() as usize;
        for i in 1..=count {
            let p = from.xy().lerp(end, i as f64 / count as f64);
            cursor = self.move_foot(world, cursor, p - cursor.xy());
            if cursor.xy().distance(p) > 0.00035 {
                return false;
            }
        }
        true
    }
}
