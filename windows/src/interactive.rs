//! Typed WinUI host messages. The host supplies interaction state, not camera
//! matrices; the shared camera, terrain, overlays and input own the behavior.
use super::{
    copy_text, guard, input,
    walking::{interactive_limits, Walking},
    Session, FAILED,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use twinview::{
    camera::{
        BoundsOptions, CameraLimits, CameraModel, CameraPose, CameraTransition, CameraUpdate,
        TransitionKind, Viewport,
    },
    gpu::Grade,
    input::{InputContext, InputController, InputEvent, MapAction},
    overlay::{FloorInput, RouteInput},
    visibility::{VisibilityQuery, MAX_VISIBILITY_POINTS},
};
const MAX_COMMAND: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Motion {
    Jump,
    Ease,
    Fly,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Command {
    Configure {
        pose: CameraPose,
        limits: CameraLimits,
    },
    Move {
        update: CameraUpdate,
        motion: Motion,
        duration_ms: Option<f64>,
        curve: Option<f64>,
    },
    Input {
        event: InputEvent,
    },
    Grade {
        dark: bool,
    },
    Lights {
        states: Vec<RoomState>,
    },
    Presentation {
        hidden: Vec<String>,
        flatten: f32,
        fade: f32,
    },
    Floor {
        input: Option<FloorInput>,
    },
    FloorView {
        lift: f32,
        lid: f32,
        base_m: Option<f32>,
    },
    Routes {
        input: RouteInput,
        #[serde(default)]
        follow_when_near: bool,
    },
    Focus {
        active: bool,
        keyboard: bool,
    },
    Visibility {
        generation: u32,
        points: Vec<Anchor>,
    },
}

#[derive(Deserialize)]
struct RoomState {
    id: String,
    state: u8,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Anchor {
    at: [f64; 2],
    height_m: Option<f64>,
    building: Option<String>,
    #[serde(default)]
    floor: bool,
}
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Query {
    Frame,
    Fit {
        corners: [[f64; 2]; 2],
        options: BoundsOptions,
    },
    Project {
        points: Vec<Anchor>,
    },
    Pick {
        point: [f64; 2],
    },
    FloorHeight,
    Visibility,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Click {
    point: [f64; 2],
    token: u32,
}
#[derive(Serialize)]
struct VisibilityResult {
    generation: u32,
    visible: Vec<bool>,
}
pub(super) struct MapState {
    camera: CameraPose,
    limits: CameraLimits,
    motion: Option<(CameraTransition, f64)>,
    input: InputController,
    clicks: Vec<Click>,
    moving: bool,
    visibility_pending: Option<(u32, VisibilityQuery)>,
    visibility: Option<VisibilityResult>,
    walking: Option<Walking>,
    foreground: bool,
    keyboard: bool,
    last_frame_ms: Option<f64>,
}
impl MapState {
    fn new(pose: CameraPose, limits: CameraLimits) -> Result<Self> {
        Ok(Self {
            camera: pose.updated(CameraUpdate::default(), limits)?,
            limits,
            motion: None,
            input: InputController::default(),
            clicks: Vec::new(),
            moving: false,
            visibility_pending: None,
            visibility: None,
            walking: None,
            foreground: true,
            keyboard: false,
            last_frame_ms: None,
        })
    }
    fn interactive_limits(&self, model: &CameraModel, viewport: Viewport) -> Result<CameraLimits> {
        if self.walking.is_some() {
            interactive_limits(model, self.camera, viewport, self.limits)
        } else {
            Ok(self.limits)
        }
    }

    fn frame(&mut self, model: &CameraModel, viewport: Viewport, now: f64) -> Result<()> {
        let last = self.last_frame_ms.replace(now).unwrap_or(now);
        let seconds = if self.foreground {
            ((now - last) / 1000.).clamp(0., 0.060)
        } else {
            0.
        };
        let limits = self.interactive_limits(model, viewport)?;
        if self.foreground && self.keyboard && self.walking.is_some() {
            // Use the common XInput adapter. Zero on disconnect and never
            // deliver device samples to a background or unfocused panel.
            let sample = (0..4)
                .map(twinview::input_xinput::sample)
                .find(|s| {
                    matches!(s, InputEvent::Controller { move_axis, look_axis, boost }
                    if *boost || move_axis.iter().chain(look_axis).any(|v| v.abs() > 0.12))
                })
                .unwrap_or(InputEvent::Controller {
                    move_axis: [0.; 2],
                    look_axis: [0.; 2],
                    boost: false,
                });
            let _ = self.input.push(sample, now);
        }
        let context = if let Some(walking) = &self.walking {
            walking.context(model, self.camera, viewport)?
        } else {
            InputContext {
                viewport: [viewport.width, viewport.height],
                bearing: self.camera.bearing,
                first_person_weight: 0.,
            }
        };
        let drawn = self.input.frame(context, now);
        if drawn.interrupted {
            self.motion = None;
        }
        if let Some((curve, started)) = &self.motion {
            let elapsed = now - started;
            self.camera = curve.at(elapsed).updated(CameraUpdate::default(), limits)?;
            if elapsed >= curve.duration_ms() {
                self.motion = None;
            }
        }
        self.clicks.clear();
        for action in &drawn.map {
            if let MapAction::Click { point, token } = *action {
                self.clicks.push(Click { point, token });
            } else if self.walking.is_none() {
                self.camera = action
                    .clone()
                    .apply(model, &self.camera, viewport, limits)?;
            }
        }
        self.moving = drawn.active || self.motion.is_some();
        if let Some(walking) = &mut self.walking {
            walking.step(model, self.camera, viewport, limits, &drawn, seconds)?;
            self.camera = walking.frame.as_ref().unwrap().pose;
        }
        if let Some((generation, query)) = &mut self.visibility_pending {
            if let Some(visible) = query.try_take()? {
                self.visibility = Some(VisibilityResult {
                    generation: *generation,
                    visible,
                });
                self.visibility_pending = None;
            }
        }
        Ok(())
    }
}

impl Session {
    fn view_for_map(&self) -> Viewport {
        Viewport {
            width: (f64::from(self.config.width) / f64::from(self.scale[0])).max(1.),
            height: (f64::from(self.config.height) / f64::from(self.scale[1])).max(1.),
            render_width: self.config.width,
            render_height: self.config.height,
        }
    }
    fn time_for_map(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.
    }
    pub(super) fn advance_map(&mut self) -> Result<()> {
        if self.map_state.is_none() {
            return Ok(());
        }
        let viewport = self.view_for_map();
        let now = self.time_for_map();
        self.gpu.device.poll(wgpu::Maintain::Poll);
        let model = CameraModel::from_scene(&self.scene)?;
        let map = self.map_state.as_mut().unwrap();
        map.frame(&model, viewport, now)?;
        let walked = map.walking.as_ref().and_then(|w| w.frame.as_ref());
        self.camera = if let Some(frame) = walked {
            frame.camera.clone()
        } else {
            model.scene_camera(&map.camera, viewport)?
        };
        self.gpu
            .set_walk_presentation(walked.filter(|f| f.first_person_weight > 0.));
        self.gpu
            .set_route_view(map.camera.zoom as f32, self.scale[0])?;
        Ok(())
    }
    pub(super) fn configure_walking(
        &mut self,
        entities: &str,
        model: &str,
        network: &str,
    ) -> Result<()> {
        let map = self
            .map_state
            .as_mut()
            .context("map camera is not configured")?;
        map.walking = Some(Walking::new(&self.scene, entities, model, network)?);
        map.last_frame_ms = None;
        Ok(())
    }
    pub(super) fn refresh_walk_support(&mut self) {
        if let Some(walk) = self.map_state.as_mut().and_then(|m| m.walking.as_mut()) {
            walk.world.refresh_support(&self.scene);
        }
    }
    fn resolve_anchor(&self, model: &CameraModel, p: &Anchor) -> Option<[f64; 3]> {
        if let Some(building) = &p.building {
            let id = u16::try_from(
                self.scene
                    .manifest
                    .buildings
                    .iter()
                    .position(|id| id == building)?,
            )
            .ok()?;
            let [x, y, z] = self.gpu.building_top(&self.scene, id)?;
            let [lng, lat] = model.lng_lat([x.into(), y.into()])?;
            return Some([lng, lat, f64::from(z)]);
        }
        let height = if p.floor {
            f64::from(self.gpu.floor_room_height()?) + p.height_m.unwrap_or(0.)
        } else if let Some(height) = p.height_m {
            height
        } else {
            model.ground_height(p.at)?
        };
        height.is_finite().then_some([p.at[0], p.at[1], height])
    }
    fn map_command(&mut self, command: Command) -> Result<()> {
        let now = self.time_for_map();
        let viewport = self.view_for_map();
        match command {
            Command::Configure { pose, limits } => {
                let state = MapState::new(pose, limits)?;
                self.camera =
                    CameraModel::from_scene(&self.scene)?.scene_camera(&state.camera, viewport)?;
                self.map_state = Some(state);
            }
            Command::Move {
                update,
                motion,
                duration_ms,
                curve,
            } => {
                let state = self
                    .map_state
                    .as_mut()
                    .context("map camera is not configured")?;
                let model = CameraModel::from_scene(&self.scene)?;
                let target = state
                    .camera
                    .updated(update, state.interactive_limits(&model, viewport)?)?;
                state.input.reset();
                state.motion = match motion {
                    Motion::Jump => {
                        state.camera = target;
                        None
                    }
                    Motion::Ease | Motion::Fly => {
                        let kind = if matches!(motion, Motion::Fly) {
                            TransitionKind::Fly
                        } else {
                            TransitionKind::Ease
                        };
                        Some((
                            CameraTransition::with_viewport(
                                state.camera,
                                target,
                                kind,
                                duration_ms,
                                curve.unwrap_or(1.42),
                                viewport,
                            )?,
                            now,
                        ))
                    }
                };
            }
            Command::Input { event } => {
                let state = self
                    .map_state
                    .as_mut()
                    .context("map camera is not configured")?;
                ensure!(state.input.push(event, now), "invalid map input");
            }
            Command::Grade { dark } => {
                self.gpu
                    .set_grade(if dark { Grade::Dark } else { Grade::Normal })
            }
            Command::Lights { states } => {
                ensure!(states.len() <= 8192, "too many room states");
                let known: std::collections::HashMap<_, _> = self
                    .scene
                    .manifest
                    .rooms
                    .iter()
                    .enumerate()
                    .map(|(i, id)| (id.as_str(), i as u32))
                    .collect();
                let (ids, modes): (Vec<_>, Vec<_>) = states
                    .iter()
                    .filter_map(|state| known.get(state.id.as_str()).map(|i| (*i, state.state)))
                    .unzip();
                self.scene.set_room_states(&ids, &modes)?;
                self.gpu.reload(&self.scene);
            }
            Command::Presentation {
                hidden,
                flatten,
                fade,
            } => {
                let ids: Vec<_> = hidden
                    .iter()
                    .filter_map(|name| {
                        self.scene
                            .manifest
                            .buildings
                            .iter()
                            .position(|id| id == name)
                            .map(|i| i as u32)
                    })
                    .collect();
                self.scene.set_hidden(&ids)?;
                self.gpu.set_building_view(flatten, fade)?;
                self.gpu.reload(&self.scene);
            }
            Command::Floor { input } => self.gpu.set_floor(&self.scene, input)?,
            Command::FloorView { lift, lid, base_m } => {
                self.gpu.set_floor_view(lift, lid, base_m)?
            }
            Command::Routes {
                input,
                follow_when_near,
            } => {
                let route = if follow_when_near
                    && self.map_state.as_ref().is_some_and(|m| m.walking.is_some())
                {
                    input.routes.get(input.chosen).cloned()
                } else {
                    None
                };
                self.gpu.set_routes(&self.scene, input)?;
                if let Some(walk) = self.map_state.as_mut().and_then(|m| m.walking.as_mut()) {
                    walk.stage(route);
                }
            }
            Command::Focus { active, keyboard } => {
                let map = self
                    .map_state
                    .as_mut()
                    .context("map camera is not configured")?;
                if !active || map.keyboard && !keyboard {
                    map.input.reset();
                }
                if map.foreground != active {
                    map.last_frame_ms = None;
                }
                map.foreground = active;
                map.keyboard = active && keyboard;
            }
            Command::Visibility { generation, points } => {
                ensure!(
                    points.len() <= MAX_VISIBILITY_POINTS,
                    "too many visibility labels"
                );
                let waiting = self
                    .map_state
                    .as_ref()
                    .context("map camera is not configured")?
                    .visibility_pending
                    .is_some();
                if !waiting {
                    let model = CameraModel::from_scene(&self.scene)?;
                    let coordinates: Vec<_> = points
                        .iter()
                        .map(|p| {
                            if let Some([lng, lat, z]) = self.resolve_anchor(&model, p) {
                                if let Some([x, y]) = model.local_xy([lng, lat]) {
                                    return [x as f32, y as f32, z as f32];
                                }
                            }
                            // Finite, far outside the viewing volume; missing anchors are hidden.
                            [1e8; 3]
                        })
                        .collect();
                    let query = self.gpu.query_visibility(&coordinates)?;
                    self.map_state.as_mut().unwrap().visibility_pending = Some((generation, query));
                }
            }
        }
        Ok(())
    }
    fn map_query(&self, query: Query) -> Result<Value> {
        let map = self
            .map_state
            .as_ref()
            .context("map camera is not configured")?;
        let model = CameraModel::from_scene(&self.scene)?;
        let viewport = self.view_for_map();
        let answer = match query {
            Query::Frame => json!({"camera":map.camera,"clicks":map.clicks,"moving":map.moving,
                                   "walk":map.walking.as_ref().map(|w| w.reply(&self.scene))}),
            Query::Fit { corners, options } => {
                json!(model.fit_bounds(&map.camera, viewport, map.limits, corners, options)?)
            }
            Query::Project { points } => {
                ensure!(
                    points.len() <= MAX_VISIBILITY_POINTS,
                    "too many projected labels"
                );
                json!(points
                    .iter()
                    .map(
                        |p| self.resolve_anchor(&model, p).and_then(|p| model.project(
                            &self.camera,
                            viewport,
                            p
                        ))
                    )
                    .collect::<Vec<_>>())
            }
            Query::Pick { point: [x, y] } => {
                if x < 0. || y < 0. || x >= viewport.width || y >= viewport.height {
                    Value::Null
                } else {
                    json!(self.gpu.pick_overlay_entity(
                        &self.scene,
                        &self.camera,
                        (x / viewport.width) as f32,
                        (y / viewport.height) as f32
                    ))
                }
            }
            Query::FloorHeight => json!(self.gpu.floor_room_height()),
            Query::Visibility => json!(map.visibility),
        };
        Ok(answer)
    }
}

#[no_mangle]
pub unsafe extern "C" fn twinview_native_map_command(
    handle: *mut Session,
    bytes: *const u8,
    length: usize,
) -> i32 {
    guard(FAILED, || {
        let cmd = serde_json::from_slice(input(bytes, length, MAX_COMMAND)?)
            .context("invalid map command")?;
        Session::from_handle(handle)?.map_command(cmd)?;
        Ok(0)
    })
}

#[no_mangle]
pub unsafe extern "C" fn twinview_native_map_query(
    handle: *mut Session,
    bytes: *const u8,
    length: usize,
    output: *mut u8,
    capacity: usize,
) -> usize {
    guard(0, || {
        let query = serde_json::from_slice(input(bytes, length, MAX_COMMAND)?)
            .context("invalid map query")?;
        let reply = serde_json::to_string(&Session::from_handle(handle)?.map_query(query)?)?;
        Ok(copy_text(&reply, output, capacity))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_managed_map_payloads() {
        let command: Command = serde_json::from_str(
            r#"{"type":"input","event":{"type":"scroll","kind":"wheel","point":[432.5,101.25],"delta":[0,-125]}}"#,
        )
        .unwrap();
        assert!(matches!(command, Command::Input { .. }));
        let command: Command = serde_json::from_str(
            r##"{"type":"routes","input":{"routes":[[[118.9,32.1],[118.901,32.102]],[{"position":[118.9,32.1],"level":0,"heightM":-9.5},{"position":[118.901,32.102],"level":2,"heightM":-4.2,"building":"campus/hall"}]],"chosen":1,"style":{"day":{"line":"#334455","casing":"#FFFFFF","alternative":"#444455"},"night":{"line":"#778899","casing":"#111111","alternative":"#556677"},"widths":{"line":[6,6],"casing":[10,10],"alternative":[6,6]}}}}"##,
        ).unwrap();
        assert!(
            matches!(command, Command::Routes { input, .. } if input.chosen == 1 && input.routes.len() == 2)
        );
    }

    #[test]
    fn accepts_a_full_campus_label_batch() {
        let point = json!({ "at": [118.9, 32.1], "heightM": -13.1 });
        // Existing building/place labels, optional authored labels and way tangents exceed 1024.
        let request: Query = serde_json::from_value(json!({
            "type":"project", "points": vec![point; 1774]
        }))
        .unwrap();
        assert!(
            matches!(request, Query::Project { points } if points.len() == 1774 && points.len() <= MAX_VISIBILITY_POINTS)
        );
    }
}
