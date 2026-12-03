//! Android input/presentation adapter for the shared authored walking world.
use anyhow::Result;
use twinview::{
    camera::{CameraLimits, CameraModel, CameraPose, CameraUpdate, Viewport},
    input::{InputContext, InputFrame},
    overlay::RoutePoint,
    scene::Scene,
    walk::{
        GroundGuide, WalkController, WalkFrame, WalkProgress, WalkSettings, WalkSurface, WalkWorld,
    },
};

const NEAR_WEIGHT: f64 = 0.5;
const ROUTE_START_M: f64 = 1.5;

/// The original map limits still govern fit and explicit map focus. Only
/// interactive zoom can continue to the shared eye height. A level camera is
/// the largest clearance at a given zoom.
pub(crate) fn interactive_limits(
    model: &CameraModel<'_>,
    pose: CameraPose,
    viewport: Viewport,
    original: CameraLimits,
    eye_m: f64,
) -> Result<CameraLimits> {
    let level = pose.updated(
        CameraUpdate {
            zoom: Some(original.max_zoom),
            pitch: Some(0.),
            ..Default::default()
        },
        original,
    )?;
    let camera = model.scene_camera(&level, viewport)?;
    let clearance = f64::from(camera.position[2]) - model.ground_height(level.center).unwrap_or(0.);
    // A small allowance for conversion to the actual f32 camera position.
    let extra = if clearance > eye_m {
        (clearance / eye_m).log2() + 0.015
    } else {
        0.
    };
    Ok(CameraLimits {
        max_zoom: (original.max_zoom + extra).min(CameraLimits::default().max_zoom),
        ..original
    })
}

fn starts_here(
    model: &CameraModel<'_>,
    foot: [f64; 3],
    surface: &WalkSurface,
    start: &RoutePoint,
) -> bool {
    let (point, wanted) = match start {
        RoutePoint::Ground(at)
        | RoutePoint::Level {
            position: at,
            level: 0,
            ..
        } => (*at, None),
        RoutePoint::Level {
            position,
            level,
            building: Some(building),
            ..
        } => (*position, Some((building.as_str(), *level))),
        _ => return false,
    };
    let same_surface = match (surface, wanted) {
        (WalkSurface::Outdoors, None) => true,
        (WalkSurface::Floor(actual), Some((building, level))) => {
            actual.building == building && actual.level == level
        }
        _ => false,
    };
    same_surface
        && model
            .local_xy(point)
            .is_some_and(|[x, y]| (x - foot[0]).hypot(y - foot[1]) <= ROUTE_START_M)
}

pub(crate) enum GuideUpdate {
    Keep,
    Original,
    Walking(GroundGuide),
}

pub(crate) struct WalkingStep {
    pub frame: WalkFrame,
    pub guide: GuideUpdate,
    pub moving: bool,
}

pub(crate) struct Walking {
    pub world: WalkWorld,
    controller: WalkController,
    settings: WalkSettings,
    selected: Option<Vec<RoutePoint>>,
    tried_selection: bool,
    showing_guide: bool,
    last_ms: Option<f64>,
}

impl Walking {
    pub(crate) fn from_artifacts(
        scene: &Scene,
        entities: &str,
        model: &str,
        graph: &str,
    ) -> Result<Self> {
        let settings = WalkSettings::default();
        Ok(Self {
            world: WalkWorld::from_artifacts(scene, entities, model, graph)?,
            controller: WalkController::new(settings)?,
            settings,
            selected: None,
            tried_selection: false,
            showing_guide: false,
            last_ms: None,
        })
    }

    pub(crate) fn stage_route(&mut self, route: Option<Vec<RoutePoint>>) {
        self.selected = route;
        self.tried_selection = false;
        self.controller.stop();
    }

    pub(crate) fn invalidate_guide(&mut self) {
        self.showing_guide = false;
    }

    pub(crate) fn reset_clock(&mut self) {
        self.last_ms = None;
    }

    pub(crate) fn new_surface(&mut self) {
        self.reset_clock();
        self.showing_guide = false;
    }

    pub(crate) fn context(
        &self,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
    ) -> Result<InputContext> {
        self.controller
            .input_context(&self.world, model, pose, viewport)
    }

    pub(crate) fn step(
        &mut self,
        model: &CameraModel<'_>,
        pose: CameraPose,
        viewport: Viewport,
        original: CameraLimits,
        input: &InputFrame,
        now_ms: f64,
        previous: Option<&WalkFrame>,
    ) -> Result<WalkingStep> {
        let limits =
            interactive_limits(model, pose, viewport, original, self.settings.eye_height_m)?;
        let elapsed_s = self
            .last_ms
            .replace(now_ms)
            .map_or(0., |t| (now_ms - t).clamp(0., 50.) / 1000.);
        let mut frame =
            self.controller
                .input(&self.world, model, pose, viewport, limits, input, elapsed_s)?;
        let near = frame.first_person_weight >= NEAR_WEIGHT;
        let manual = input.walk.ground_tap.is_some()
            || input.walk.floor_step != 0
            || input.walk.move_axis.iter().any(|x| x.abs() > 0.10);
        let mut started = false;
        // The selected planner route is not a teleport. Arm it once, and
        // consume it only when feet really reach its authored start support.
        if near && !manual && !self.tried_selection && frame.progress == WalkProgress::Idle {
            if let (Some(points), Some(foot), Some(surface)) =
                (&self.selected, frame.foot_m, frame.support.as_ref())
            {
                if points
                    .first()
                    .is_some_and(|start| starts_here(model, foot, surface, start))
                {
                    self.tried_selection = true;
                    started = self
                        .controller
                        .follow(&self.world, model, points.clone())
                        .is_ok();
                    if started {
                        frame.progress = WalkProgress::Walking;
                        frame.next_turn =
                            self.controller.guide(&self.world).and_then(|g| g.next_turn);
                    }
                }
            }
        }
        let path = near
            && matches!(
                frame.progress,
                WalkProgress::Walking | WalkProgress::Passage(_)
            );
        let guide = if path && (!self.showing_guide || started || input.walk.ground_tap.is_some()) {
            match self.controller.guide(&self.world) {
                Some(guide) => {
                    self.showing_guide = true;
                    GuideUpdate::Walking(guide)
                }
                None if self.showing_guide => {
                    self.showing_guide = false;
                    GuideUpdate::Original
                }
                None => GuideUpdate::Keep,
            }
        } else if !path && self.showing_guide {
            self.showing_guide = false;
            GuideUpdate::Original
        } else {
            GuideUpdate::Keep
        };
        // Braking/look settling need a few frames after input is released.
        let settling = near
            && previous.is_some_and(|last| {
                let changed = |a: &[f32], b: &[f32], tolerance: f32| {
                    a.iter().zip(b).any(|(x, y)| (x - y).abs() > tolerance)
                };
                changed(&frame.camera.position, &last.camera.position, 0.001)
                    || changed(&frame.camera.quaternion, &last.camera.quaternion, 0.0001)
            });
        let moving = path || settling;
        Ok(WalkingStep {
            frame,
            guide,
            moving,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twinview::{camera::CameraPadding, terrain::Terrain, walk::FloorKey};

    fn model(terrain: &Terrain) -> CameraModel<'_> {
        CameraModel::new([682_000., 3_555_000.], terrain).unwrap()
    }
    fn pose() -> CameraPose {
        CameraPose {
            center: [118.926, 32.113],
            zoom: 21.,
            bearing: -24.,
            pitch: 0.,
            padding: CameraPadding::default(),
        }
    }
    #[test]
    fn tall_and_portrait_surfaces_reach_the_same_eye_height_without_altering_fit() {
        let terrain = Terrain::default();
        let m = model(&terrain);
        let original = CameraLimits {
            min_zoom: 13.5,
            max_zoom: 21.,
            min_pitch: 0.,
            max_pitch: 60.,
        };
        for [width, height] in [[400, 566], [360, 960], [412, 723]] {
            let viewport = Viewport::pixels(width, height);
            let limits = interactive_limits(&m, pose(), viewport, original, 1.6).unwrap();
            assert!(limits.max_zoom > original.max_zoom);
            assert_eq!((limits.min_zoom, limits.max_pitch), (13.5, 60.));
            let cap = pose()
                .updated(
                    CameraUpdate {
                        zoom: Some(limits.max_zoom),
                        ..Default::default()
                    },
                    limits,
                )
                .unwrap();
            assert!((1.56..=1.6).contains(&f64::from(
                m.scene_camera(&cap, viewport).unwrap().position[2]
            )));
            assert_eq!(original.max_zoom, 21.);
        }
    }

    #[test]
    fn a_route_start_needs_its_real_support_and_cannot_pull_from_far_away() {
        let terrain = Terrain::default();
        let m = model(&terrain);
        let p = pose().center;
        let [x, y] = m.local_xy(p).unwrap();
        let floor = WalkSurface::Floor(FloorKey {
            building: "仙林/教1".into(),
            level: 2,
        });
        let start = RoutePoint::Level {
            position: p,
            level: 2,
            height_m: 8.,
            building: Some("仙林/教1".into()),
        };
        assert!(starts_here(&m, [x, y, 8.], &floor, &start));
        assert!(!starts_here(&m, [x, y, 8.], &WalkSurface::Outdoors, &start));
        assert!(!starts_here(&m, [x + 4., y, 8.], &floor, &start));
        assert!(!starts_here(&m, [x, y, 8.], &floor, &RoutePoint::Ground(p)));
        assert!(starts_here(
            &m,
            [x, y, 0.],
            &WalkSurface::Outdoors,
            &RoutePoint::Ground(p)
        ));
    }
}
