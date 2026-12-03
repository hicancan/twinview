//! Windows lifetime and input bridge for the shared walking controller.
use super::{guard, input, Session, FAILED};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::str;
use twinview::{
    camera::{CameraLimits, CameraModel, CameraPose, CameraUpdate, Viewport},
    input::{InputContext, InputFrame},
    overlay::RoutePoint,
    scene::Scene,
    walk::{WalkController, WalkFrame, WalkSettings, WalkSurface, WalkWorld},
};

const MAX_WORLD_ASSET: usize = 16 * 1024 * 1024;
// The shared controller admits a short approach to a threshold, not a jump.
const ROUTE_START_M: f64 = 0.36;

pub(super) struct Walking {
    pub world: WalkWorld,
    controller: WalkController,
    pending_route: Option<Vec<RoutePoint>>,
    pub frame: Option<WalkFrame>,
    route_held: bool,
}
impl Walking {
    pub fn new(scene: &Scene, entities: &str, model: &str, network: &str) -> Result<Self> {
        let world = WalkWorld::from_artifacts(scene, entities, model, network)?;
        Ok(Self {
            world,
            controller: WalkController::new(WalkSettings::default())?,
            pending_route: None,
            frame: None,
            route_held: false,
        })
    }

    pub fn context(
        &self,
        model: &CameraModel,
        pose: CameraPose,
        vp: Viewport,
    ) -> Result<InputContext> {
        self.controller.input_context(&self.world, model, pose, vp)
    }

    pub fn stage(&mut self, path: Option<Vec<RoutePoint>>) {
        self.controller.stop();
        self.pending_route = path;
        self.route_held = false;
    }

    pub fn step(
        &mut self,
        model: &CameraModel,
        pose: CameraPose,
        vp: Viewport,
        limits: CameraLimits,
        input: &InputFrame,
        seconds: f64,
    ) -> Result<()> {
        let next = self
            .controller
            .input(&self.world, model, pose, vp, limits, input, seconds)?;
        if seconds > 0.
            && next.first_person_weight >= 0.5
            && input.walk.move_axis.iter().all(|v| v.abs() <= 0.06)
            && input.walk.floor_step == 0
            && input.walk.ground_tap.is_none()
            && !matches!(next.progress, twinview::walk::WalkProgress::Passage(_))
        {
            if let Some(path) = self.pending_route.as_ref() {
                match near_start(model, path.first(), &next) {
                    Ok(true) => {
                        let route = self.pending_route.take().unwrap();
                        self.route_held =
                            self.controller.follow(&self.world, model, route).is_err();
                    }
                    Ok(false) => (),
                    Err(_) => {
                        self.pending_route = None;
                        self.route_held = true;
                    }
                }
            }
        }
        self.frame = Some(next);
        Ok(())
    }

    pub fn reply(&self, scene: &Scene) -> Value {
        let Some(f) = &self.frame else {
            return Value::Null;
        };
        let floor_base = match (&f.support, f.foot_m) {
            (Some(WalkSurface::Floor(floor)), Some(foot))
                if !matches!(f.progress, twinview::walk::WalkProgress::Passage(_)) =>
            {
                scene
                    .building_base_height(&floor.building)
                    .map(|base| foot[2] - f64::from(base))
                    .filter(|z| z.is_finite() && *z >= -0.02)
                    .map(|z| z.max(0.))
            }
            _ => None,
        };
        json!({"support":f.support,"footM":f.foot_m,"eyeOverSupportM":f.eye_over_support_m,
               "firstPersonWeight":f.first_person_weight,"progress":f.progress,"floorBaseM":floor_base,
               "routePending":self.pending_route.is_some(),"routeHeld":self.route_held})
    }
}

fn near_start(model: &CameraModel, start: Option<&RoutePoint>, frame: &WalkFrame) -> Result<bool> {
    let Some(start) = start else {
        bail!("walking route has no start");
    };
    let (position, floor) = match start {
        RoutePoint::Ground(position)
        | RoutePoint::Level {
            position, level: 0, ..
        } => (*position, None),
        RoutePoint::Level {
            position,
            level,
            building: Some(building),
            ..
        } if !building.is_empty() => (*position, Some((building.as_str(), *level))),
        _ => bail!("walking route start has no canonical floor"),
    };
    let at = model
        .local_xy(position)
        .context("invalid walking route origin")?;
    let (Some(surface), Some(foot)) = (&frame.support, frame.foot_m) else {
        return Ok(false);
    };
    let on_same_support = match (surface, floor) {
        (WalkSurface::Outdoors, None) => true,
        (WalkSurface::Floor(key), Some((building, level))) => {
            key.building == building && key.level == level
        }
        _ => false,
    };
    Ok(on_same_support && (at[0] - foot[0]).hypot(at[1] - foot[1]) <= ROUTE_START_M)
}

/// Preserve the app's overview/fit limits; only the interactive orbit needs
/// enough scale to reach the shared physical eye height at any legal pitch.
/// The common lens's altitude is proportional to 2^-zoom at a fixed viewport.
pub(super) fn interactive_limits(
    model: &CameraModel,
    pose: CameraPose,
    vp: Viewport,
    base: CameraLimits,
) -> Result<CameraLimits> {
    let absolute = CameraLimits::default();
    let flat = pose.updated(
        CameraUpdate {
            zoom: Some(base.max_zoom),
            pitch: Some(0.),
            ..CameraUpdate::default()
        },
        absolute,
    )?;
    let reference = model.scene_camera(&flat, vp)?;
    let ground = model.ground_height(pose.center).unwrap_or(0.);
    let at_base = f64::from(reference.position[2]) - ground;
    // A small height margin avoids leaving the eye above the exact target due
    // to the scene camera's f32 position and a resize between input frames.
    let eye = WalkSettings::default().eye_height_m;
    let max_zoom =
        (base.max_zoom + (at_base / (eye - 0.005)).max(1.).log2()).min(absolute.max_zoom);
    Ok(CameraLimits { max_zoom, ..base })
}

#[no_mangle]
pub unsafe extern "C" fn twinview_native_set_walk_world(
    handle: *mut Session,
    entities: *const u8,
    entities_len: usize,
    model: *const u8,
    model_len: usize,
    network: *const u8,
    network_len: usize,
) -> i32 {
    guard(FAILED, || {
        let session = Session::from_handle(handle)?;
        let entities = str::from_utf8(input(entities, entities_len, MAX_WORLD_ASSET)?)?;
        let model = str::from_utf8(input(model, model_len, MAX_WORLD_ASSET)?)?;
        let network = str::from_utf8(input(network, network_len, MAX_WORLD_ASSET)?)?;
        session.configure_walking(entities, model, network)?;
        Ok(0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use twinview::terrain::Terrain;

    #[test]
    fn zoom_reaches_shared_eye_without_expanding_overview_policy() {
        let terrain = Terrain::default();
        let model = CameraModel::new([681692., 3554893.], &terrain).unwrap();
        let base = CameraLimits {
            min_zoom: 13.5,
            max_zoom: 21.,
            min_pitch: 0.,
            max_pitch: 72.,
        };
        let pose = CameraPose {
            center: [118.927, 32.11],
            zoom: 16.,
            bearing: -24.,
            pitch: 52.,
            padding: Default::default(),
        };
        for vp in [
            Viewport::pixels(960, 540),
            Viewport::pixels(1200, 900),
            Viewport::pixels(3840, 2160),
        ] {
            let live = interactive_limits(&model, pose, vp, base).unwrap();
            assert!(live.max_zoom > base.max_zoom);
            assert_eq!(live.min_zoom, base.min_zoom);
            for pitch in [0., 45., 72.] {
                let end = pose
                    .updated(
                        CameraUpdate {
                            zoom: Some(live.max_zoom),
                            pitch: Some(pitch),
                            ..Default::default()
                        },
                        live,
                    )
                    .unwrap();
                let raw = model.scene_camera(&end, vp).unwrap().position[2];
                assert!(f64::from(raw) <= WalkSettings::default().eye_height_m);
            }
        }
    }

    #[test]
    fn bridge_rejects_a_missing_session() {
        assert_eq!(
            unsafe {
                twinview_native_set_walk_world(
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                    std::ptr::null(),
                    0,
                )
            },
            FAILED
        );
    }

    #[test]
    #[ignore = "set WINDOWS_WALK_CAMPUS to the canonical v5 campus directory"]
    fn canonical_world_with_real_camera_binding_without_gpu() {
        use std::{fs, fs::File, path::PathBuf};
        use twinview::scene::Manifest;
        let root =
            PathBuf::from(std::env::var_os("WINDOWS_WALK_CAMPUS").expect("fixture directory"));
        let manifest: Manifest =
            serde_json::from_reader(File::open(root.join("twin/manifest.json")).unwrap()).unwrap();
        let mut pack = File::open(root.join("twin/twin.pack")).unwrap();
        let eager = manifest.eager.read(&mut pack).unwrap();
        let scene = Scene::from_manifest(manifest, &eager).unwrap();
        let src = ["entities.json", "model.json", "network.json"]
            .map(|name| fs::read_to_string(root.join(name)).unwrap());
        let mut walking = Walking::new(&scene, &src[0], &src[1], &src[2]).unwrap();
        assert_eq!(walking.world.floor_count(), 23);
        assert!(walking.world.usable_connections() > 1);
        assert!(Walking::new(&scene, "null", &src[1], &src[2]).is_err());
        assert!(Walking::new(
            &scene,
            &src[0],
            &src[1],
            &src[2].replace("wayfind-graph/2", "wayfind-graph/1")
        )
        .is_err());
        let model = CameraModel::from_scene(&scene).unwrap();
        let base = CameraLimits {
            min_zoom: 13.5,
            max_zoom: 21.,
            min_pitch: 0.,
            max_pitch: 72.,
        };
        let vp = Viewport::pixels(960, 540);
        let graph: Value = serde_json::from_str(&src[2]).unwrap();
        let start = graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|n| {
                let position = [n[0].as_f64()?, n[1].as_f64()?];
                let area = &scene.manifest.chunks;
                let [x, y] = model.local_xy(position)?;
                let within = area.iter().any(|c| {
                    f64::from(c.bounds[0]) <= x
                        && x <= f64::from(c.bounds[2])
                        && f64::from(c.bounds[1]) <= y
                        && y <= f64::from(c.bounds[3])
                });
                (n[2].as_i64()? == 0
                    && within
                    && WalkController::new(WalkSettings::default())
                        .unwrap()
                        .place(
                            &walking.world,
                            &twinview::walk::WalkTarget {
                                xy: [x, y],
                                surface: WalkSurface::Outdoors,
                            },
                        )
                        .is_ok())
                .then_some(position)
            })
            .expect("dry authored exterior");
        let pose = CameraPose {
            center: start,
            zoom: 19.,
            bearing: 0.,
            pitch: 0.,
            padding: Default::default(),
        };
        let limits = interactive_limits(&model, pose, vp, base).unwrap();
        let near = pose
            .updated(
                CameraUpdate {
                    zoom: Some(limits.max_zoom),
                    ..Default::default()
                },
                limits,
            )
            .unwrap();
        walking
            .step(&model, near, vp, limits, &InputFrame::default(), 0.016)
            .unwrap();
        let frame = walking.frame.as_ref().unwrap();
        assert!(matches!(frame.support, Some(WalkSurface::Outdoors)));
        assert!(
            (frame.eye_over_support_m - 1.6).abs() < 0.002 && frame.first_person_weight > 0.999
        );
        assert!(walking.reply(&scene)["support"]["kind"] == "outdoors");
        walking
            .step(&model, pose, vp, limits, &InputFrame::default(), 0.016)
            .unwrap();
        assert!(walking.frame.as_ref().unwrap().first_person_weight < 0.001);
    }
}
