//! Shared renderer on a retained Android Surface, loaded through UniFFI.
use crate::{
    file_range::FileRange,
    input_timeline::{has_held_walk, InputTimeline},
    walking::{GuideUpdate, Walking, WalkingStep},
    window,
};
use anyhow::{ensure, Context, Result};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::{sync::Mutex, time::Instant};
use twinview::{
    camera::{BoundsOptions, CameraLimits, CameraModel, CameraPose, CameraTransition, CameraUpdate, TransitionKind, Viewport},
    gpu::Renderer,
    input::{InputContext, InputController, InputEvent, Key, MapAction},
    overlay::{FloorInput, RouteInput, RoutePoint},
    scene::{Camera, Manifest, Scene},
    walk::WalkFrame,
};

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum TwinRenderError {
    #[error("{reason}")]
    Failed { reason: String },
}

impl From<anyhow::Error> for TwinRenderError {
    fn from(value: anyhow::Error) -> Self {
        Self::Failed {
            reason: format!("{value:#}"),
        }
    }
}

#[derive(uniffi::Record)]
pub struct PresentedFrame {
    pub first: bool,
    pub adapter: String,
    pub width: u32,
    pub height: u32,
    pub draws: u32,
    pub eager_wire_bytes: u64,
    pub elapsed_ms: f64,
    pub more_visible: bool,
    pub moving: bool,
    pub pose: String,
    pub input: String,
}

struct Attached {
    // Drop the surface and GPU before dropping the NDK reference.
    surface: wgpu::Surface<'static>,
    gpu: Renderer,
    config: wgpu::SurfaceConfiguration,
    _window: window::NativeWindow,
    presented: bool,
}

fn dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        (1..=4096).contains(&width) && (1..=4096).contains(&height),
        "invalid Android render viewport"
    );
    Ok(())
}

impl Attached {
    fn new(window: window::NativeWindow, scene: &Scene, width: u32, height: u32) -> Result<Self> {
        dimensions(width, height)?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..Default::default()
        });
        // SAFETY: Attached owns the window reference until after its wgpu surface drops.
        let surface = unsafe { instance.create_surface_unsafe(window.handles()) }
            .context("create Android Vulkan surface")?;
        let (gpu, config) = pollster::block_on(Renderer::create(
            &instance,
            Some(&surface),
            scene,
            width,
            height,
        ))
        .context("initialize Android renderer")?;
        Ok(Self {
            surface,
            gpu,
            config: config.context("Android Vulkan surface has no configuration")?,
            _window: window,
            presented: false,
        })
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        dimensions(width, height)?;
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.gpu.device, &self.config);
            self.gpu.resize(width, height);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Presentation {
    lift: f32,
    lid: f32,
    base_m: Option<f32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Projection {
    at: [f64; 2],
    height_m: Option<f64>,
    building: Option<String>,
    #[serde(default)]
    floor: bool,
}

struct State {
    pack: FileRange,
    scene: Scene,
    attached: Option<Attached>,
    pose: CameraPose,
    last: Option<Camera>,
    limits: CameraLimits,
    solar: Vec3,
    routes: Option<RouteInput>,
    floor: Option<FloorInput>,
    floor_view: Presentation,
    building_view: (f32, f32),
    pixel_ratio: f32,
    input: InputController,
    transition: Option<(Instant, CameraTransition)>,
    start: Instant,
    input_time: InputTimeline,
    walking: Option<Walking>,
    last_walk: Option<WalkFrame>,
    walk_route: Option<Vec<RoutePoint>>,
    walk_route_json: Option<String>,
}

impl State {
    fn open(manifest_json: &str, fd: i32, offset: u64, length: u64,
            camera_json: &str, altitude: f64, azimuth: f64) -> Result<Self> {
        let start = Instant::now();
        let manifest: Manifest = serde_json::from_str(manifest_json).context("decode scene manifest")?;
        ensure!(manifest.pack_size()? == length, "pack span length disagrees with asset");
        let mut pack = FileRange::duplicate(fd, offset, length)?;
        let eager = manifest.eager.read(&mut pack)?;
        let scene = Scene::from_manifest(manifest, &eager)?;
        let limits: CameraLimits = serde_json::from_str(r#"{"minZoom":13.5,"maxZoom":21,"maxPitch":60}"#)?;
        let pose = serde_json::from_str::<CameraPose>(camera_json)?.updated(CameraUpdate::default(), limits)?;
        Ok(Self {
            pack, scene, attached: None, pose, last: None, limits, solar: light(altitude, azimuth)?,
            routes: None, floor: None, floor_view: Presentation::default(),
            building_view: (1., 0.), pixel_ratio: 1., input: InputController::default(),
            transition: None, start, input_time: InputTimeline::default(),
            walking: None, last_walk: None, walk_route: None, walk_route_json: None,
        })
    }

    fn viewport(&self) -> Option<Viewport> {
        self.attached.as_ref().map(|a| Viewport {
            width: f64::from(a.config.width) / f64::from(self.pixel_ratio),
            height: f64::from(a.config.height) / f64::from(self.pixel_ratio),
            render_width: a.config.width,
            render_height: a.config.height,
        })
    }

    fn set_pose(&mut self, next: CameraPose, duration: f64, curve: f64, fly: bool) -> Result<()> {
        ensure!(duration.is_finite() && duration >= 0., "invalid animation duration");
        if duration == 0. || self.viewport().is_none() {
            self.pose = next;
            self.transition = None;
        } else if let Some(viewport) = self.viewport() {
            let kind = if fly { TransitionKind::Fly } else { TransitionKind::Ease };
            let animation = CameraTransition::with_viewport(self.pose, next, kind, Some(duration), curve, viewport)?;
            self.transition = Some((Instant::now(), animation));
        }
        Ok(())
    }

    fn preserve_interactive_zoom(&self) -> CameraLimits {
        CameraLimits { max_zoom: self.limits.max_zoom.max(self.pose.zoom), ..self.limits }
    }

    fn apply_presentation(&self, view: &mut Attached) -> Result<()> {
        if let Some(routes) = &self.routes { view.gpu.set_routes(&self.scene, routes.clone())?; }
        if let Some(floor) = &self.floor { view.gpu.set_floor(&self.scene, Some(floor.clone()))?; }
        let p = self.floor_view;
        view.gpu.set_floor_view(p.lift, p.lid, p.base_m)?;
        view.gpu.set_building_view(self.building_view.0, self.building_view.1)?;
        Ok(())
    }

    fn frame(&mut self, now_ms: f64) -> Result<Option<PresentedFrame>> {
        let stamp_ms = self.start.elapsed().as_secs_f64() * 1000.;
        let Some(viewport) = self.viewport() else { return Ok(None); };
        let target = {
            let view = self.attached.as_ref().expect("viewport requires a surface");
            match view.surface.get_current_texture() {
                Ok(texture) => texture,
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    view.surface.configure(&view.gpu.device, &view.config);
                    return Ok(None);
                }
                Err(wgpu::SurfaceError::Timeout) => return Ok(None),
                Err(error) => return Err(error).context("acquire Android frame"),
            }
        };
        if let Some((now, animation)) = &self.transition {
            let elapsed = now.elapsed().as_secs_f64() * 1000.;
            self.pose = animation.at(elapsed);
            if elapsed >= animation.duration_ms() { self.transition = None; }
        }
        let model = CameraModel::from_scene(&self.scene)?;
        let (ticks, suspended) = self.input_time.begin(now_ms, self.walking.is_some());
        if suspended {
            if let Some(bridge) = &mut self.walking {
                bridge.reset_clock();
            }
        }
        let mut click = None;
        let mut gesture = false;
        let mut interrupted = false;
        let mut live = false;
        let mut guide = GuideUpdate::Keep;
        let mut walking: Option<WalkingStep> = None;
        // Coarse presentation must not consume a whole gesture at its release.
        // H2 and the walking controller share this monotonic timeline; only
        // the final camera is submitted to the surface.
        for tick in ticks {
            let context = if let Some(bridge) = &self.walking {
                bridge.context(&model, self.pose, viewport)?
            } else {
                InputContext { viewport: [viewport.width, viewport.height],
                    bearing: self.pose.bearing, first_person_weight: 0. }
            };
            let input = self.input.frame(context, tick);
            if input.interrupted {
                self.transition = None;
                interrupted = true;
            }
            gesture |= input.walk.ground_tap.is_some()
                || input.walk.move_axis.iter().any(|x| x.abs() > 0.1)
                || input.walk.look_degrees.iter().any(|x| x.abs() > 0.01);
            for op in &input.map {
                match op {
                    MapAction::Click { point, token } => click = Some((*point, *token)),
                    MapAction::Transform { .. } => gesture = true,
                }
            }
            live = input.active || input.pending;
            if let Some(bridge) = &mut self.walking {
                let previous = walking.as_ref().map(|step| &step.frame).or(self.last_walk.as_ref());
                let mut step = bridge.step(&model, self.pose, viewport, self.limits, &input, tick, previous)?;
                let change = std::mem::replace(&mut step.guide, GuideUpdate::Keep);
                if !matches!(change, GuideUpdate::Keep) {
                    guide = change;
                }
                self.pose = step.frame.pose;
                live |= has_held_walk(&input) || step.moving;
                walking = Some(step);
            } else {
                for op in &input.map {
                    if matches!(op, MapAction::Transform { .. }) {
                        self.pose = op.clone().apply(&model, &self.pose, viewport, self.limits)?;
                    }
                }
            }
        }
        self.input_time.finish(live);
        let camera = if let Some(step) = &walking {
            step.frame.camera.clone()
        } else {
            model.scene_camera(&self.pose, viewport)?
        };
        let view = self.attached.as_mut().expect("viewport requires a surface");
        let first = !view.presented;
        if !first {
            if let Some(id) = self.scene.visible(&camera).into_iter().next() {
                if !self.scene.has_palette() {
                    let bytes = self.scene.manifest.palette.span.read(&mut self.pack)?;
                    self.scene.set_palette(&bytes)?;
                }
                let bytes = self.scene.manifest.chunks[id].span.read(&mut self.pack)?;
                self.scene.add(id, &bytes)?;
                if let Some(bridge) = &mut self.walking { bridge.world.refresh_support(&self.scene); }
                view.gpu.reload(&self.scene);
            }
        }
        match &guide {
            GuideUpdate::Keep => {}
            GuideUpdate::Original => view.gpu.set_routes(&self.scene,
                self.routes.clone().unwrap_or_else(|| RouteInput { routes: vec![], chosen: 0, style: None }))?,
            GuideUpdate::Walking(guide) => view.gpu.set_walk_guide(&self.scene, Some(guide),
                self.routes.as_ref().and_then(|r| r.style.clone()))?,
        }
        view.gpu.set_walk_presentation(walking.as_ref().map(|w| &w.frame).filter(|f| f.first_person_weight >= 0.5));
        view.gpu.set_route_view(self.pose.zoom as f32, self.pixel_ratio)?;
        view.gpu.observe_frame(stamp_ms);
        let texture_view = target.texture.create_view(&Default::default());
        let draws = view.gpu.draw(&texture_view, &camera, self.solar, self.start.elapsed().as_secs_f32());
        target.present();
        view.presented = true;
        view.gpu.device.poll(wgpu::Maintain::Poll);
        let walk = walking.as_ref().map(|w| {
            let frame = &w.frame;
            serde_json::json!({
                "support": frame.support, "footM": frame.foot_m, "eyeOverSupportM": frame.eye_over_support_m,
                "firstPersonWeight": frame.first_person_weight, "progress": frame.progress
            })
        });
        let packet = serde_json::json!({"gesture":gesture,"interrupted":interrupted,"click":click,
            "roomHeight":view.gpu.floor_room_height(), "walk":walk});
        let result = PresentedFrame {
            first, adapter: view.gpu.adapter_name.clone(),
            width: camera.width, height: camera.height, draws,
            eager_wire_bytes: self.scene.manifest.eager.length,
            elapsed_ms: self.start.elapsed().as_secs_f64() * 1000.0,
            more_visible: !self.scene.visible(&camera).is_empty(),
            moving: self.input_time.wants_frame() || self.transition.is_some(),
            pose: serde_json::to_string(&self.pose)?, input: packet.to_string(),
        };
        self.last = Some(camera);
        self.last_walk = walking.map(|step| step.frame);
        Ok(Some(result))
    }
}

fn light(altitude: f64, azimuth: f64) -> Result<Vec3> {
    ensure!(altitude.is_finite() && (-90. ..=90.).contains(&altitude) && azimuth.is_finite(), "invalid solar angles");
    let altitude = altitude.to_radians() as f32;
    let azimuth = azimuth.to_radians() as f32;
    Ok(Vec3::new(altitude.cos()*azimuth.sin(), altitude.cos()*azimuth.cos(), altitude.sin()))
}

#[derive(Serialize)]
struct Hit { building: String, room: Option<String> }

#[derive(uniffi::Object)]
pub struct TwinRenderer { state: Mutex<State> }

impl TwinRenderer {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, State>> {
        self.state.lock().ok().context("Android renderer state is unavailable")
    }
}


#[uniffi::export]
impl TwinRenderer {
    #[uniffi::constructor]
    pub fn open_asset(manifest_json: String, fd: i32, pack_offset: u64, pack_length: u64,
                      camera_json: String, altitude: f64, azimuth: f64) -> std::result::Result<Self, TwinRenderError> {
        Ok(Self { state: Mutex::new(State::open(&manifest_json, fd, pack_offset, pack_length,
                                                &camera_json, altitude, azimuth)?) })
    }

    pub fn attach(&self, surface_token: u64, width: u32, height: u32, pixel_ratio: f32) -> std::result::Result<(), TwinRenderError> {
        let window = window::take(surface_token).context("Android window token is missing or consumed")?;
        if !(pixel_ratio.is_finite() && pixel_ratio > 0.) { return Err(anyhow::anyhow!("invalid display density").into()); }
        let mut state = self.state()?;
        state.attached = None;
        state.last = None;
        state.last_walk = None;
        if let Some(walking) = &mut state.walking { walking.new_surface(); }
        state.pixel_ratio = pixel_ratio;
        let mut next = Attached::new(window, &state.scene, width, height)?;
        state.apply_presentation(&mut next)?;
        state.attached = Some(next);
        Ok(())
    }

    pub fn resize(&self, width: u32, height: u32) -> std::result::Result<(), TwinRenderError> {
        let mut state = self.state()?;
        state.last = None;
        state.last_walk = None;
        if let Some(view) = &mut state.attached { view.resize(width, height)?; }
        Ok(())
    }

    pub fn detach(&self) -> std::result::Result<(), TwinRenderError> {
        let mut state = self.state()?;
        state.attached = None;
        state.last = None;
        state.last_walk = None;
        if let Some(walking) = &mut state.walking { walking.new_surface(); }
        state.transition = None;
        state.input.reset();
        state.input_time.reset();
        Ok(())
    }

    pub fn draw_frame(&self, now_ms: f64) -> std::result::Result<Option<PresentedFrame>, TwinRenderError> {
        Ok(self.state()?.frame(now_ms)?)
    }

    pub fn input_events(&self, json: String, now_ms: f64) -> std::result::Result<(), TwinRenderError> {
        let events: Vec<InputEvent> = serde_json::from_str(&json).context("decode Android input")?;
        let mut s = self.state()?;
        let State { input, input_time, .. } = &mut *s;
        for event in events { input_time.enqueue(input, event, now_ms); }
        Ok(())
    }

    /// Install the three canonical artifacts from the same package as the scene.
    pub fn configure_walking(&self, entities: String, model: String, graph: String) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        let mut walking = Walking::from_artifacts(&s.scene, &entities, &model, &graph)?;
        walking.stage_route(s.walk_route.clone());
        s.walking = Some(walking);
        s.last_walk = None;
        Ok(())
    }

    pub fn set_walking_route(&self, json: String) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        if s.walk_route_json.as_ref() != Some(&json) {
            let points: Option<Vec<RoutePoint>> = serde_json::from_str(&json).context("decode selected walking route")?;
            if points.as_ref().is_some_and(|p| !(2..=12_288).contains(&p.len())) {
                return Err(anyhow::anyhow!("invalid Android walking route").into());
            }
            if let Some(walking) = &mut s.walking { walking.stage_route(points.clone()); }
            s.walk_route = points;
            s.walk_route_json = Some(json);
        }
        Ok(())
    }

    /// An existing floor control issues the same one-shot edge as a keyboard.
    pub fn step_walking_floor(&self, up: bool, now_ms: f64) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        let key = if up { Key::PageUp } else { Key::PageDown };
        let State { input, input_time, .. } = &mut *s;
        for pressed in [true, false] { input_time.enqueue(input, InputEvent::Key { key, pressed }, now_ms); }
        Ok(())
    }

    pub fn adjust(&self, json: String, duration: f64, curve: f64, fly: bool) -> std::result::Result<(), TwinRenderError> {
        let update: CameraUpdate = serde_json::from_str(&json).context("decode camera update")?;
        let mut s = self.state()?;
        let limits = if update.zoom.is_some() { s.limits } else { s.preserve_interactive_zoom() };
        let next = s.pose.updated(update, limits)?;
        Ok(s.set_pose(next, duration, curve, fly)?)
    }

    pub fn fit(&self, json: String, duration: f64) -> std::result::Result<(), TwinRenderError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Fit { bounds: [[f64;2];2], options: BoundsOptions, min_zoom: Option<f64> }
        let config: Fit = serde_json::from_str(&json).context("decode fit bounds")?;
        let mut s = self.state()?;
        if let Some(viewport) = s.viewport() {
            let model = CameraModel::from_scene(&s.scene)?;
            if let Some(mut next) = model.fit_bounds(&s.pose, viewport, s.limits, config.bounds, config.options)? {
                if let Some(min) = config.min_zoom {
                    // Preserve the fitted on-screen centre when applying the client's minimum.
                    next = next.updated(CameraUpdate { zoom: Some(next.zoom.max(min)), ..Default::default() }, s.limits)?;
                }
                s.set_pose(next, duration, 1.42, true)?;
            }
        }
        Ok(())
    }

    pub fn steer(&self, turn: f64, lean: f64, max_pitch: f64, duration: f64) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        let next = s.pose.updated(CameraUpdate { bearing: Some(s.pose.bearing+turn),
            pitch: Some((s.pose.pitch+lean).min(max_pitch)), ..Default::default() }, s.preserve_interactive_zoom())?;
        Ok(s.set_pose(next, duration, 1.42, false)?)
    }

    pub fn project_points(&self, json: String) -> std::result::Result<String, TwinRenderError> {
        let points: Vec<Projection> = serde_json::from_str(&json).context("decode projected points")?;
        let s = self.state()?;
        let (Some(viewport), Some(camera)) = (s.viewport(), s.last.as_ref()) else { return Ok("[]".into()); };
        let model = CameraModel::from_scene(&s.scene)?;
        let floor_z = s.attached.as_ref().and_then(|v| v.gpu.floor_room_height());
        let result: Vec<_> = points.into_iter().map(|p| {
            let [x,y] = p.at;
            let z = if p.floor { f64::from(floor_z?) } else {
                let ground = if let Some(building)=p.building.as_ref() {
                    s.scene.building_base_height(building).map(f64::from).or_else(|| model.ground_height(p.at))?
                } else if let Some(height)=p.height_m { return model.project(camera,viewport,[x,y,height]); }
                else { model.ground_height(p.at)? };
                ground + p.height_m.unwrap_or(0.)
            };
            model.project(camera,viewport,[x,y,z])
        }).collect();
        Ok(serde_json::to_string(&result).context("encode projected points")?)
    }

    pub fn unproject_point(&self, x: f64, y: f64) -> std::result::Result<String, TwinRenderError> {
        let s = self.state()?;
        let v = s.viewport().zip(s.last.as_ref());
        let point = v.and_then(|(viewport,camera)| CameraModel::from_scene(&s.scene).ok()?.unproject(camera,viewport,[x,y],None));
        Ok(serde_json::to_string(&point).context("encode ground position")?)
    }

    pub fn pick_at(&self, x: f64, y: f64, radius: f64) -> std::result::Result<String, TwinRenderError> {
        let s = self.state()?;
        let (Some(v),Some(camera),Some(viewport))=(&s.attached,s.last.as_ref(),s.viewport()) else {return Ok("null".into())};
        let r = radius.clamp(0.,32.);
        let result = [[0.,0.],[-r,0.],[r,0.],[0.,-r],[0.,r]].into_iter().find_map(|[dx,dy]| {
            let a=(x+dx)/viewport.width;let b=(y+dy)/viewport.height;
            if !(0. ..=1.).contains(&a) || !(0. ..=1.).contains(&b) { return None; }
            if let (Some(walking), Some(frame)) = (&s.walking, &s.last_walk) {
                v.gpu.pick_walk_entity(&s.scene, &walking.world, frame, a as f32, b as f32)
            } else {
                v.gpu.pick_overlay_entity(&s.scene,camera,a as f32,b as f32)
            }
        }).map(|hit| Hit{building:hit.building,room:hit.room});
        Ok(serde_json::to_string(&result).context("encode picked entity")?)
    }

    /// Derive the sun from this scene's WGS84 origin and an ISO date/time.
    /// Offset-free values are interpreted in Beijing, as in the web and Windows hosts.
    pub fn set_time(&self, iso: String) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        s.solar = s.scene.manifest.sun(&iso)?;
        Ok(())
    }

    pub fn set_sun(&self, altitude: f64, azimuth: f64) -> std::result::Result<(), TwinRenderError> {
        self.state()?.solar = light(altitude,azimuth)?;
        Ok(())
    }

    pub fn set_room_lights(&self, ids: Vec<String>) -> std::result::Result<(), TwinRenderError> {
        let mut s=self.state()?;
        let id: std::collections::HashSet<_> = ids.iter().map(String::as_str).collect();
        let keys: Vec<_> = s.scene.manifest.rooms.iter().enumerate()
            .filter_map(|(i,name)| id.contains(name.as_str()).then_some(i)).collect();
        let State {scene,attached,..} = &mut *s;
        scene.set_lights(&keys)?;
        if let Some(view)=attached { view.gpu.reload(scene); }
        Ok(())
    }

    /// Use an existing release's interval-only JSON. None clears emission and the schedule.
    pub fn set_room_light_schedule(&self, json: Option<String>, iso: String) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        let State {scene,attached,..} = &mut *s;
        if scene.set_room_light_schedule(json.as_deref(), &iso)? {
            if let Some(view) = attached { view.gpu.reload(scene); }
        }
        Ok(())
    }

    /// The host supplies the same scene instant as the clock or time slider.
    pub fn update_room_light_schedule(&self, iso: String) -> std::result::Result<(), TwinRenderError> {
        let mut s = self.state()?;
        let State {scene,attached,..} = &mut *s;
        if scene.update_room_light_schedule(&iso)? {
            if let Some(view) = attached { view.gpu.reload(scene); }
        }
        Ok(())
    }

    pub fn set_routes(&self, json: String) -> std::result::Result<(), TwinRenderError> {
        let input: RouteInput = serde_json::from_str(&json).context("decode route overlays")?;
        let mut s=self.state()?;
        let State {scene,attached,routes,walking,..} = &mut *s;
        if let Some(view)=attached { view.gpu.set_routes(scene,input.clone())?; }
        if let Some(walking) = walking { walking.invalidate_guide(); }
        *routes=Some(input);
        Ok(())
    }

    pub fn set_floor(&self, json: String) -> std::result::Result<(), TwinRenderError> {
        let input: Option<FloorInput> = serde_json::from_str(&json).context("decode floor overlays")?;
        let mut s=self.state()?;
        let State {scene,attached,floor,..} = &mut *s;
        if let Some(view)=attached { view.gpu.set_floor(scene,input.clone())?; }
        *floor=input;
        Ok(())
    }

    pub fn set_floor_view(&self, lift: f32, lid: f32, base_m: Option<f32>) -> std::result::Result<(), TwinRenderError> {
        let mut s=self.state()?;
        if let Some(view)=&mut s.attached { view.gpu.set_floor_view(lift,lid,base_m)?; }
        s.floor_view=Presentation{lift,lid,base_m};
        Ok(())
    }

    pub fn set_building_view(&self, flatten: f32, fade: f32) -> std::result::Result<(), TwinRenderError> {
        let mut s=self.state()?;
        if let Some(view)=&mut s.attached { view.gpu.set_building_view(flatten,fade)?; }
        s.building_view=(flatten,fade);
        Ok(())
    }
}
