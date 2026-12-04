//! Opt-in WASM transport. The controller, support and rendering stay in Rust.
use super::{err, Viewer};
use crate::{
    camera::{CameraLimits, CameraModel, CameraPose, Viewport},
    input::InputFrame,
    overlay::{RoutePoint, RouteStyle},
    walk::{
        FloorKey, PreparedWalkStart, RoomDoor, WalkController, WalkFrame, WalkSettings,
        WalkSurface, WalkTarget, WalkWorld,
    },
};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

pub(super) struct WalkingHost {
    pub world: WalkWorld,
    controller: WalkController,
    start: Option<BrowserWalkStart>,
    pub pending: Option<WalkFrame>,
    pub presented: Option<WalkFrame>,
    pub owns_guide: bool,
}

struct BrowserWalkStart {
    prepared: PreparedWalkStart,
    style: Option<RouteStyle>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Configure {
    #[serde(default)]
    settings: WalkSettings,
    #[serde(default)]
    doors: Vec<RoomDoor>,
    start: Option<Target>,
}
#[derive(Deserialize)]
struct Target {
    position: [f64; 2],
    level: Option<i32>,
    building: Option<String>,
}
impl Target {
    fn resolve(
        self,
        model: &CameraModel<'_>,
        current: Option<WalkSurface>,
    ) -> anyhow::Result<WalkTarget> {
        use anyhow::{ensure, Context};
        let surface = match (self.level, self.building) {
            (None, None) => current.unwrap_or_default(),
            (Some(0), None) => WalkSurface::Outdoors,
            (Some(level), Some(building)) if level != 0 => {
                ensure!(
                    !building.is_empty(),
                    "a walking building ID must not be empty"
                );
                WalkSurface::Floor(FloorKey { building, level })
            }
            _ => anyhow::bail!("a nonzero walking level needs its building"),
        };
        Ok(WalkTarget {
            xy: model
                .local_xy(self.position)
                .context("invalid walking longitude/latitude")?,
            surface,
        })
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    pose: CameraPose,
    width: f64,
    height: f64,
    render_width: u32,
    render_height: u32,
}
impl View {
    fn viewport(&self) -> Viewport {
        Viewport {
            width: self.width,
            height: self.height,
            render_width: self.render_width,
            render_height: self.render_height,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    view: View,
    limits: CameraLimits,
    input: InputFrame,
    elapsed_s: f64,
}
fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, JsValue> {
    serde_json::from_str(json).map_err(err)
}

#[wasm_bindgen]
impl Viewer {
    pub fn configure_walk(
        &mut self,
        entities: &str,
        model: &str,
        graph: &str,
        options: &str,
    ) -> Result<String, JsValue> {
        let options: Configure = parse(options)?;
        let mut world =
            WalkWorld::from_artifacts(&self.scene, entities, model, graph).map_err(err)?;
        world.set_room_doors(options.doors).map_err(err)?;
        let mut controller = WalkController::new(options.settings).map_err(err)?;
        if let Some(target) = options.start {
            let model = CameraModel::from_scene(&self.scene).map_err(err)?;
            controller
                .place(&world, &target.resolve(&model, None).map_err(err)?)
                .map_err(err)?;
        }
        let summary = serde_json::json!({
            "floors":world.floor_count(),"usablePassages":world.usable_connections(),
            "heldPassages":world.withheld_connections()
        });
        self.clear_walk()?;
        self.walking = Some(WalkingHost {
            world,
            controller,
            start: None,
            pending: None,
            presented: None,
            owns_guide: false,
        });
        Ok(summary.to_string())
    }

    pub fn spawn_walk(&mut self, request: &str) -> Result<Option<String>, JsValue> {
        #[derive(Deserialize)]
        struct Spawn {
            view: View,
            limits: CameraLimits,
            target: Target,
        }
        let r: Spawn = parse(request)?;
        let walk = self.walking.as_mut().ok_or_else(|| err("no authored walking world"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let target = r.target.resolve(&model, None).map_err(err)?;
        let pose = walk.controller.spawn_at(
            &walk.world, &model, r.view.pose, r.view.viewport(), r.limits, &target,
        ).map_err(err)?;
        let Some(pose) = pose else { return Ok(None); };
        walk.pending = None;
        walk.start = None;
        if walk.owns_guide {
            self.renderer.set_walk_guide(&self.scene, None, None).map_err(err)?;
            walk.owns_guide = false;
        }
        serde_json::to_string(&pose).map(Some).map_err(err)
    }

    pub fn clear_walk(&mut self) -> Result<(), JsValue> {
        if self.walking.take().is_some_and(|w| w.owns_guide) {
            self.renderer
                .set_walk_guide(&self.scene, None, None)
                .map_err(err)?;
        }
        self.renderer.set_walk_presentation(None);
        Ok(())
    }

    pub fn walk_weight(&self, request: &str) -> Result<f64, JsValue> {
        let Some(walk) = self.walking.as_ref() else {
            return Ok(0.);
        };
        let view: View = parse(request)?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        Ok(walk
            .controller
            .input_context(&walk.world, &model, view.pose, view.viewport())
            .map_err(err)?
            .first_person_weight)
    }

    pub fn step_walk(&mut self, request: &str) -> Result<String, JsValue> {
        let step: Step = parse(request)?;
        let walk = self
            .walking
            .as_mut()
            .ok_or_else(|| err("no authored walking world"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let frame = walk
            .controller
            .input(
                &walk.world,
                &model,
                step.view.pose,
                step.view.viewport(),
                step.limits,
                &step.input,
                step.elapsed_s,
            )
            .map_err(err)?;
        if step.input.walk.ground_tap.is_some() {
            if let Some(guide) = walk.controller.guide(&walk.world) {
                self.renderer
                    .set_walk_guide(&self.scene, Some(&guide), None)
                    .map_err(err)?;
                walk.owns_guide = true;
            }
        }
        let result = serde_json::to_string(&frame).map_err(err)?;
        walk.pending = Some(frame);
        Ok(result)
    }

    pub fn walk_to(&mut self, request: &str) -> Result<bool, JsValue> {
        let target: Target = parse(request)?;
        let walk = self
            .walking
            .as_mut()
            .ok_or_else(|| err("no authored walking world"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let target = target
            .resolve(&model, walk.controller.current_surface(&walk.world))
            .map_err(err)?;
        if !walk
            .controller
            .walk_to(&walk.world, &model, &target)
            .map_err(err)?
        {
            return Ok(false);
        }
        let guide = walk.controller.guide(&walk.world);
        self.renderer
            .set_walk_guide(&self.scene, guide.as_ref(), None)
            .map_err(err)?;
        walk.owns_guide = guide.is_some();
        Ok(true)
    }

    pub fn follow_route(&mut self, request: &str, palette: &str) -> Result<(), JsValue> {
        let route: Vec<RoutePoint> = parse(request)?;
        let style: Option<RouteStyle> = parse(palette)?;
        let walk = self
            .walking
            .as_mut()
            .ok_or_else(|| err("no authored walking world"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        walk.controller
            .follow(&walk.world, &model, route)
            .map_err(err)?;
        let guide = walk.controller.guide(&walk.world);
        self.renderer
            .set_walk_guide(&self.scene, guide.as_ref(), style)
            .map_err(err)?;
        walk.owns_guide = guide.is_some();
        Ok(())
    }

    pub fn plan_walk_start(&mut self, route: &str, style: &str) -> Result<String, JsValue> {
        let route: Vec<RoutePoint> = parse(route)?;
        let style: Option<RouteStyle> = parse(style)?;
        let walk = self
            .walking
            .as_mut()
            .ok_or_else(|| err("no authored walking world"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let prepared = walk
            .controller
            .prepare_following(&walk.world, &model, route)
            .map_err(err)?;
        let result =
            serde_json::to_string(&prepared.as_ref().map(PreparedWalkStart::start)).map_err(err)?;
        walk.start = prepared.map(|prepared| BrowserWalkStart { prepared, style });
        Ok(result)
    }

    pub fn preview_walk_start(&self, request: &str) -> Result<String, JsValue> {
        let view: View = parse(request)?;
        let walk = self
            .walking
            .as_ref()
            .ok_or_else(|| err("no authored walking world"))?;
        let start = walk
            .start
            .as_ref()
            .ok_or_else(|| err("no pending route start"))?;
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let camera = walk
            .controller
            .preview_following(
                &start.prepared,
                &walk.world,
                &model,
                view.pose,
                view.viewport(),
            )
            .map_err(err)?;
        serde_json::to_string(&camera).map_err(err)
    }

    pub fn finish_walk_start(&mut self, request: &str) -> Result<bool, JsValue> {
        let view: View = parse(request)?;
        let walk = self
            .walking
            .as_mut()
            .ok_or_else(|| err("no authored walking world"))?;
        let Some(BrowserWalkStart { prepared, style }) = walk.start.take() else {
            return Ok(false);
        };
        let model = CameraModel::from_scene(&self.scene).map_err(err)?;
        let landed = walk
            .controller
            .land_following_with(
                prepared,
                &walk.world,
                &model,
                view.pose,
                view.viewport(),
                |guide| {
                    self.renderer
                        .set_walk_guide(&self.scene, Some(&guide), style)
                },
            )
            .map_err(err)?;
        if landed {
            walk.owns_guide = true;
        }
        Ok(landed)
    }

    pub fn cancel_walk_start(&mut self) {
        if let Some(walk) = self.walking.as_mut() {
            walk.start = None;
        }
    }

    pub fn stop_walking(&mut self) -> Result<(), JsValue> {
        if let Some(walk) = self.walking.as_mut() {
            walk.controller.stop();
            if walk.owns_guide {
                self.renderer
                    .set_walk_guide(&self.scene, None, None)
                    .map_err(err)?;
                walk.owns_guide = false;
            }
        }
        Ok(())
    }
}
