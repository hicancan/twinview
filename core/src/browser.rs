//! wasm-bindgen boundary: transfer each NJTS section once, keep geometry in Rust.
use crate::{
    gpu::{Grade, Renderer},
    overlay::FloorMesh,
    scene::{Camera, Scene},
    visibility::{VisibilityQuery, SLOT_COUNT},
};
use wasm_bindgen::prelude::*;

#[path = "browser_bake.rs"]
mod bake_bridge;
#[path = "browser_eager.rs"]
mod eager_bridge;
pub use eager_bridge::EagerReceiver;
#[path = "browser_camera.rs"]
mod camera_bridge;
#[path = "browser_input.rs"]
mod input_bridge;
#[path = "browser_walk.rs"]
mod walk_bridge;
#[wasm_bindgen]
pub fn supports_webgl() -> bool {
    cfg!(feature = "webgl-fallback")
}
fn err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}
#[wasm_bindgen]
pub struct Viewer {
    surface: wgpu::Surface<'static>,
    instance: wgpu::Instance,
    gl: bool,
    renderer: Renderer,
    scene: Scene,
    solar: Option<(String, glam::Vec3)>,
    config: wgpu::SurfaceConfiguration,
    upload: Option<crate::gpu::upload::Pending>,
    walking: Option<walk_bridge::WalkingHost>,
    pending_floor: Option<Option<FloorMesh>>,
    pending_floor_view: Option<(f32, f32, Option<f32>)>,
    visibility: [Option<VisibilityQuery>; SLOT_COUNT],
}
fn check_backend(gl: bool) -> Result<(), JsValue> {
    if gl && !supports_webgl() { return Err(err("This WebGPU-only build has no WebGL 2 fallback.")); }
    console_error_panic_hook::set_once();
    Ok(())
}

#[wasm_bindgen]
pub struct ViewerStartup {
    surface: wgpu::Surface<'static>,
    instance: wgpu::Instance,
    device: crate::gpu::DeviceStage,
    width: u32,
    height: u32,
    gl: bool,
    transparent: bool,
}

impl ViewerStartup {
    async fn open(
        canvas: web_sys::HtmlCanvasElement, gl: bool, transparent: bool,
    ) -> Result<Self, JsValue> {
        let width = canvas.width().max(1);
        let height = canvas.height().max(1);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: if gl { wgpu::Backends::GL } else { wgpu::Backends::BROWSER_WEBGPU },
            ..Default::default()
        });
        let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(err)?;
        let device = Renderer::prepare_device(&instance,Some(&surface),width,height,transparent)
            .await.map_err(err)?;
        Ok(Self { surface,instance,device,width,height,gl,transparent })
    }

    async fn complete(self, scene: Scene, assets: Option<crate::scene::eager::Assets>) -> Result<Viewer, JsValue> {
        let Self { surface,instance,device,width,height,gl,transparent } = self;
        let result = if let Some(assets) = assets {
            Renderer::create_prepared(device,&scene,width,height,transparent,assets).await
        } else {
            Renderer::create_unprepared_from_device(device,&scene,width,height,transparent).await
        };
        let (renderer, config) = result.map_err(err)?;
        Ok(Viewer {
            surface, instance, gl, renderer, scene,
            config: config.ok_or_else(|| err("no surface configuration"))?,
            solar: None,
            upload: None,
            walking: None,
            pending_floor: None,
            pending_floor_view: None,
            visibility: std::array::from_fn(|_| None),
        })
    }
}

#[wasm_bindgen]
impl ViewerStartup {
    pub async fn finish(self, eager: EagerReceiver) -> Result<Viewer, JsValue> {
        let (scene, assets) = eager.finish()?;
        self.complete(scene,Some(assets)).await
    }
}

#[wasm_bindgen]
impl Viewer {
    #[wasm_bindgen(js_name=create)]
    pub async fn create(
        canvas: web_sys::HtmlCanvasElement,
        manifest: String,
        eager: Vec<u8>,
        gl: bool,
        transparent_sky: Option<bool>,
    ) -> Result<Viewer, JsValue> {
        check_backend(gl)?;
        let scene = Scene::new(&manifest, &eager).map_err(err)?;
        ViewerStartup::open(canvas, gl, transparent_sky.unwrap_or(false)).await?
            .complete(scene,None).await
    }

    pub async fn create_prepared(
        canvas: web_sys::HtmlCanvasElement,
        eager: EagerReceiver,
        gl: bool,
        transparent_sky: Option<bool>,
    ) -> Result<Viewer, JsValue> {
        Self::prepare_device(canvas, gl, transparent_sky).await?.finish(eager).await
    }

    /// Start the single adapter/device transaction while the Worker bakes.
    pub async fn prepare_device(
        canvas: web_sys::HtmlCanvasElement,
        gl: bool,
        transparent_sky: Option<bool>,
    ) -> Result<ViewerStartup, JsValue> {
        check_backend(gl)?;
        ViewerStartup::open(canvas,gl,transparent_sky.unwrap_or(false)).await
    }

    pub fn bind_canvas(&mut self, canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
        if self.gl {
            return Err(err("WebGL 2 cannot move between canvas contexts."));
        }
        let (width, height) = (canvas.width().max(1), canvas.height().max(1));
        let surface = self
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(err)?;
        self.config.width = width;
        self.config.height = height;
        surface.configure(&self.renderer.device, &self.config);
        self.renderer.resize(width, height);
        self.surface = surface;
        Ok(())
    }
    pub fn adapter(&self) -> String {
        self.renderer.adapter_name.clone()
    }
    pub fn needed(&self, json: &str) -> Result<Vec<u32>, JsValue> {
        let c: Camera = serde_json::from_str(json).map_err(err)?;
        c.check().map_err(err)?;
        Ok(self.scene.visible(&c).iter().map(|i| *i as u32).collect())
    }
    pub fn stream_targets(&self, json: &str) -> Result<Vec<u32>, JsValue> {
        let camera: Camera = serde_json::from_str(json).map_err(err)?;
        camera.check().map_err(err)?;
        Ok(self.scene.stream_visible(&camera).into_iter().map(|i| i as u32).collect())
    }
    pub fn stream_lod_drop(&self, json: &str) -> Result<Vec<u32>, JsValue> {
        let cam: Camera = serde_json::from_str(json).map_err(err)?;
        cam.check().map_err(err)?;
        Ok(self.scene.stream_lod_drop(&cam).into_iter().map(|i| i as u32).collect())
    }
    pub fn priority(&self) -> Vec<u32> {
        self.scene.priority().iter().map(|&i| i as u32).collect()
    }
    pub fn set_palette(&mut self, bytes: &[u8]) -> Result<(), JsValue> {
        self.scene.set_palette(bytes).map_err(err)
    }
    pub fn detail_in_view(&self, id: u32, camera: &str) -> Result<bool, JsValue> {
        let c: Camera = serde_json::from_str(camera).map_err(err)?;
        Ok(self.renderer.detail_in_view(id as usize, &c))
    }
    pub fn add(&mut self, idx: u32, bytes: &[u8]) -> Result<(), JsValue> {
        self.scene.add(idx as usize, bytes).map_err(err)?;
        self.renderer.reload(&self.scene);
        if let Some(walk)=self.walking.as_mut() { walk.world.refresh_support(&self.scene); }
        Ok(())
    }
    pub fn lights(&mut self, ids: &[u32]) -> Result<(), JsValue> {
        self.scene
            .set_lights(&ids.iter().map(|i| *i as usize).collect::<Vec<_>>())
            .map_err(err)?;
        self.renderer.reload(&self.scene);
        Ok(())
    }
    pub fn room_states(&mut self, ids: &[u32], states: &[u8]) -> Result<(), JsValue> {
        self.scene.set_room_states(ids, states).map_err(err)?;
        self.renderer.reload(&self.scene);
        Ok(())
    }
    pub fn set_room_light_schedule(&mut self, json: Option<String>, iso: &str) -> Result<(), JsValue> {
        if self.scene.set_room_light_schedule(json.as_deref(), iso).map_err(err)? {
            self.renderer.reload(&self.scene);
        }
        Ok(())
    }
    pub fn scheduled_room_light(&self, room: &str, iso: &str) -> Result<String, JsValue> {
        Ok(self.scene.scheduled_room_light(room, iso).map_err(err)?.as_str().into())
    }
    pub fn set_hidden(&mut self, ids: &[u32]) -> Result<(), JsValue> {
        self.scene.set_hidden(ids).map_err(err)?;
        self.renderer.reload(&self.scene);
        Ok(())
    }
    pub fn set_grade(&mut self, dark: bool) {
        self.renderer.set_grade(if dark { Grade::Dark } else { Grade::Normal });
    }
    pub fn begin_visibility(&mut self, points: &[f32]) -> Result<u32, JsValue> {
        let slot = self.visibility.iter_mut().position(|q| q.is_none())
            .ok_or_else(|| err("both visibility readbacks are in flight"))?;
        if points.len() % 3 != 0 {
            return Err(err("visibility points must be campus XYZ triples"));
        }
        let points = bytemuck::try_cast_slice(points).map_err(err)?;
        self.visibility[slot] = Some(self.renderer.query_visibility(points).map_err(err)?);
        Ok(slot as u32)
    }
    pub fn poll_visibility(&mut self, id: u32) -> Result<Option<Vec<u8>>, JsValue> {
        let slot = self.visibility.get_mut(id as usize)
            .ok_or_else(|| err("invalid visibility ticket"))?;
        let query = slot.as_mut().ok_or_else(|| err("visibility ticket already read"))?;
        self.renderer.device.poll(wgpu::Maintain::Poll);
        match query.try_take() {
            Ok(None) => Ok(None),
            result => {
                *slot = None;
                result.map(|values| values.map(|v| v.into_iter().map(u8::from).collect())).map_err(err)
            }
        }
    }
    pub fn set_building_view(&mut self, flatten: f32, fade: f32) -> Result<(), JsValue> {
        self.renderer.set_building_view(flatten, fade).map_err(err)
    }
    pub fn set_routes(&mut self, json: &str) -> Result<(), JsValue> {
        self.renderer.set_routes(&self.scene, serde_json::from_str(json).map_err(err)?).map_err(err)?;
        if let Some(walk)=self.walking.as_mut() { walk.owns_guide=false; }
        Ok(())
    }
    pub fn set_route_view(&mut self, zoom: f32, pixel_ratio: f32) -> Result<(), JsValue> {
        self.renderer.set_route_view(zoom, pixel_ratio).map_err(err)
    }
    pub fn set_floor(&mut self, json: &str) -> Result<(), JsValue> {
        let mut next = self.renderer.prepare_floor(&self.scene, serde_json::from_str(json).map_err(err)?)
            .map_err(err)?;
        if let Some(next) = &mut next {
            if let Some(Some(old)) = &self.pending_floor {
                next.restore_view(old);
            } else if let Some((lift, lid, base)) = self.pending_floor_view {
                if self.renderer.current_floor().is_some_and(|f| f.building == next.building && f.level == next.level) {
                    let _ = next.set_view(lift, lid, base);
                }
            }
        }
        self.pending_floor = Some(next);
        self.pending_floor_view = None;
        Ok(())
    }
    pub fn set_floor_view(&mut self, lift: f32, lid: f32, base: Option<f32>) -> Result<(), JsValue> {
        if let Some(floor) = self.pending_floor.as_mut().and_then(Option::as_mut) {
            return floor.set_view(lift, lid, base).map_err(err);
        }
        if let Some(floor) = self.renderer.current_floor().filter(|_| self.pending_floor.is_none()) {
            floor.check_view(lift, lid, base).map_err(err)?;
            // No mesh or visibility change until the matching frame is drawn.
            let prior = self.pending_floor_view.and_then(|v| v.2);
            self.pending_floor_view = Some((lift, lid, base.or(prior)));
        } else if !(0. ..=1.).contains(&lift) || !(0. ..=1.).contains(&lid)
            || base.is_some_and(|v| !v.is_finite() || v < 0.) {
            return Err(err("invalid floor presentation"));
        }
        Ok(())
    }
    pub fn floor_room_height(&self) -> Option<f32> {
        if let Some(floor) = &self.pending_floor {
            return floor.as_ref().map(FloorMesh::room_height);
        }
        let base = self.pending_floor_view.and_then(|v| v.2);
        self.renderer.current_floor().map(|f| f.room_height_at(base))
    }
    pub fn building_base_height(&self, id: &str) -> Option<f32> {
        self.scene.building_base_height(id)
    }
    pub fn highlight(&mut self, building: u32, room: u32) -> Result<(), JsValue> {
        self.scene.set_highlight(building, room).map_err(err)?;
        self.renderer.reload(&self.scene);
        Ok(())
    }
    pub fn observe_frame(&mut self, stamp_ms: f64) {
        self.renderer.observe_frame(stamp_ms);
    }

    pub fn reset_frame_timing(&mut self) {
        self.renderer.reset_frame_timing();
    }

    pub fn raster_metrics(&self) -> Vec<f64> {
        let (width, height) = self.renderer.raster_size();
        vec![f64::from(width), f64::from(height), self.renderer.render_target_bytes() as f64,
            crate::quality::FRAME_TARGET_MS]
    }

    pub fn frame(&mut self, json: &str, iso: &str, t: f32) -> Result<u32, JsValue> {
        let c: Camera = serde_json::from_str(json).map_err(err)?;
        c.check().map_err(err)?;
        if self.scene.update_room_light_schedule(iso).map_err(err)? {
            self.renderer.reload(&self.scene);
        }
        if self.config.width != c.width || self.config.height != c.height {
            self.config.width = c.width;
            self.config.height = c.height;
            self.surface.configure(&self.renderer.device, &self.config);
            self.renderer.resize(c.width, c.height);
        }
        let frame = self.surface.get_current_texture().map_err(err)?;
        let view = frame.texture.create_view(&Default::default());
        let solar = if let Some((_, v)) = self.solar.as_ref().filter(|(cached, _)| cached == iso) {
            *v
        } else {
            let v = self.scene.manifest.sun(iso).map_err(err)?;
            self.solar = Some((iso.to_owned(), v));
            v
        };
        if let Some(floor) = self.pending_floor.take() {
            self.renderer.install_floor(&self.scene, floor);
        }
        if let Some((lift, lid, base)) = self.pending_floor_view.take() {
            self.renderer.set_floor_view(lift, lid, base).map_err(err)?;
        }
        let mut walked = self.walking.as_mut().and_then(|w| w.pending.take());
        if self.walking.as_ref().is_some_and(|w| !w.owns_guide) {
            if let Some(f)=walked.as_mut() { f.next_turn=None; }
        }
        self.renderer.set_walk_presentation(walked.as_ref());
        let draws = self.renderer.draw(&view, &c, solar, t);
        frame.present();
        if let Some(walk)=self.walking.as_mut() { walk.presented=walked; }
        Ok(draws)
    }
    pub fn pick(&self, json: &str, x: f32, y: f32) -> Result<Option<String>, JsValue> {
        let c: Camera = serde_json::from_str(json).map_err(err)?;
        Ok(self
            .renderer
            .pick(&c, x, y)
            .map(|i| self.scene.manifest.buildings[i as usize].clone()))
    }
    pub fn pick_entity(&self, json: &str, x: f32, y: f32) -> Result<String, JsValue> {
        let c: Camera = serde_json::from_str(json).map_err(err)?;
        c.check().map_err(err)?;
        let hit = if let Some((walk,view))=self.walking.as_ref().and_then(|w|w.presented.as_ref().map(|f|(w,f))) {
            self.renderer.pick_walk_entity(&self.scene,&walk.world,view,x,y)
        } else {
            self.renderer.pick_overlay_entity(&self.scene, &c, x, y)
        };
        let building = hit.as_ref().map(|h| &h.building);
        let room = hit.as_ref().and_then(|h| h.room.as_ref());
        Ok(serde_json::json!({ "building":building, "room":room }).to_string())
    }
}
#[wasm_bindgen]
pub fn orbit_camera(x: f32, y: f32, z: f32, az: f32, elev: f32, r: f32, w: u32, h: u32) -> String {
    let target = glam::Vec3::new(x, y, z);
    let eye =
        target + r * glam::Vec3::new(az.sin() * elev.cos(), -az.cos() * elev.cos(), elev.sin());
    serde_json::to_string(&Camera::looking(eye, target, w, h)).unwrap()
}
