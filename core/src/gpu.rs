//! The native, WebGPU, and WebGL 2 paths share the same draw graph and WGSL.
use crate::{
    look::{Crown, GeometryBudget, WaterPlane, CROWN_CARDS},
    night::NightGround,
    quality::{raster_size, FrameBudget},
    overlay::{FloorInput, FloorMesh, PickedEntity, RouteGeometry, RouteInput, RouteStyle},
    walk::{GroundGuide, WalkFrame, WalkWorld},
    overlay_gpu::OverlayGpu,
    scene::*,
    visibility::{PresentedDepth, Visibility, VisibilityQuery, MAX_VISIBILITY_POINTS},
};
use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use std::{collections::BTreeMap, sync::{Mutex, OnceLock}};
use wgpu::{self as w, util::DeviceExt};
const RG: w::TextureFormat = w::TextureFormat::Rgba8Unorm;
const SHADOW_SIZE: u32 = 2048;
// Camera views use reversed float depth (see Camera::NEAR_DEPTH); orthographic shadow cascades keep ordinary depth.
const DEP: w::TextureFormat = w::TextureFormat::Depth32Float;
pub(crate) const VIEW_DEPTH_COMPARE: w::CompareFunction = w::CompareFunction::GreaterEqual;
const ATTRS: [w::VertexAttribute; 7] =
    w::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2,3=>Float32,4=>Uint32,5=>Float32,6=>Uint32];
const SHADOW_ATTRS: [w::VertexAttribute; 3] = [ATTRS[0], ATTRS[4], ATTRS[6]];
const CANOPY_ATTRS: [w::VertexAttribute; 5] =
    w::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x2,3=>Uint32,4=>Float32];
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    vp: [f32; 16],
    inv: [f32; 16],
    near: [f32; 16],
    far: [f32; 16],
    reflected_vp: [f32; 16],
    eye: [f32; 4],
    sun: [f32; 4],
    screen: [f32; 4],
    view: [f32; 4],
    cascade: [f32; 4],
    shadow_texel_m: [f32; 4],
    water: [f32; 4],
    presentation: [f32; 4],
    lamp_mapping: [f32; 4],
    ground_bake_mapping: [f32; 4],
    ground_bake_grade: [f32; 4],
    depth_encoding: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShadowFrame {
    vp: [f32; 16],
    presentation: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Mat {
    base: [f32; 4],
    joint: [f32; 4],
    size: [f32; 4],
    extra: [f32; 4],
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Grade {
    #[default]
    Normal,
    Dark,
}

pub struct Renderer {
    pub device: w::Device,
    pub queue: w::Queue,
    pub adapter_name: String,
    pub format: w::TextureFormat,
    eager: Batch,
    detail: BTreeMap<usize, Batch>,
    entity_texture: w::Texture,
    entity_flags: Vec<[u8;4]>,
    overlays: OverlayGpu,
    overlay_routes: Option<RouteInput>,
    walk_vignette: f32,
    presentation: [f32; 4],
    frame: w::Buffer,
    lights: [w::Buffer; 2],
    shade: PassPipelines,
    shadow: PassPipelines,
    reflect: PassPipelines,
    lake: Option<WaterPlane>,
    post: w::RenderPipeline,
    sh_group: [w::BindGroup; 2],
    surf_group: w::BindGroup,
    post_layout: w::BindGroupLayout,
    post_group: w::BindGroup,
    shadows: [w::TextureView; 2],
    hdr: w::TextureView,
    nd: w::TextureView,
    depth: w::TextureView,
    point: w::Sampler,
    mirror: MirrorTargets,
    mirror_sampler: w::Sampler,
    width: u32,
    height: u32,
    presentation_size: (u32, u32),
    frame_budget: FrameBudget,
    upscaler: Option<Upscaler>,
    scaled_color: Option<ScaledColor>,
    last_depth: Mutex<Option<PresentedDepth>>,
    visibility: OnceLock<Visibility>,
    night_lamps: Option<Batch>,
    lamp_mapping: [f32; 4],
    ground_bake_mapping: [f32; 4],
    ground_bake_grade: [f32; 4],
    lamp_count: usize,
}
fn texture(
    d: &w::Device,
    label: &str,
    width: u32,
    height: u32,
    format: w::TextureFormat,
    sample: bool,
) -> w::TextureView {
    d.create_texture(&w::TextureDescriptor {
        label: Some(label),
        size: w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format,
        usage: w::TextureUsages::RENDER_ATTACHMENT
            | if sample {
                w::TextureUsages::TEXTURE_BINDING
            } else {
                w::TextureUsages::empty()
            },
        view_formats: &[],
    })
    .create_view(&Default::default())
}
/// Lazy: an unscaled renderer creates no extra pipeline or color allocation.
struct Upscaler {
    pipeline: w::RenderPipeline,
    layout: w::BindGroupLayout,
    sampler: w::Sampler,
}
struct ScaledColor {
    view: w::TextureView,
    group: w::BindGroup,
}
impl Upscaler {
    fn new(d: &w::Device, format: w::TextureFormat) -> Self {
        let shader = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("presentation upscale"),
            source: w::ShaderSource::Wgsl(include_str!("upscale.wgsl").into()),
        });
        let pipeline = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("presentation upscale"),
            layout: None,
            vertex: w::VertexState {
                module: &shader,
                entry_point: "vs",
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(w::FragmentState {
                module: &shader,
                entry_point: "fs",
                targets: &[Some(w::ColorTargetState { format, blend: None, write_mask: w::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
        });
        let layout = pipeline.get_bind_group_layout(0);
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            label: Some("bilinear presentation upscale"),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        Self { pipeline, layout, sampler }
    }

    fn target(&self, d: &w::Device, format: w::TextureFormat, width: u32, height: u32) -> ScaledColor {
        let view = texture(d, "scaled final color", width, height, format, true);
        let group = group(d, &self.layout, &[
            w::BindingResource::TextureView(&view),
            w::BindingResource::Sampler(&self.sampler),
        ]);
        ScaledColor { view, group }
    }
}
struct MirrorTargets {
    color: w::Texture,
    view: w::TextureView,
    depth: w::TextureView,
}
impl MirrorTargets {
    fn new(d: &w::Device, width: u32, height: u32) -> Self {
        let (width, height) = (width.div_ceil(2), height.div_ceil(2));
        let color = d.create_texture(&w::TextureDescriptor {
            label: Some("planar radiance"),
            size: w::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: RG,
            usage: w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = color.create_view(&Default::default());
        let depth = texture(d, "mirror depth", width, height, DEP, false);
        Self { color, view, depth }
    }
}
struct PassPipelines {
    mesh: w::RenderPipeline,
    crown: w::RenderPipeline,
}

fn mesh_buffers(d: &w::Device, g: &Geometry) -> (w::Buffer, w::Buffer, u32) {
    let buf = |name, bytes: &[u8], usage| {
        d.create_buffer_init(&w::util::BufferInitDescriptor {
            label: Some(name),
            contents: if bytes.is_empty() { &[0u8; 4] } else { bytes },
            usage,
        })
    };
    (
        buf(
            "world vertices",
            bytemuck::cast_slice(&g.v),
            w::BufferUsages::VERTEX,
        ),
        buf(
            "indices",
            bytemuck::cast_slice(&g.i),
            w::BufferUsages::INDEX,
        ),
        g.i.len() as u32,
    )
}
struct Batch {
    geometry: Geometry,
    vertex: w::Buffer,
    index: w::Buffer,
    count: u32,
    crown: Option<w::Buffer>,
}
impl Batch {
    fn new(device: &w::Device, geometry: Geometry) -> Self {
        let (vertex, index, count) = mesh_buffers(device, &geometry);
        let crown = (!geometry.crowns.is_empty()).then(|| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: Some("instanced canopies"),
                contents: bytemuck::cast_slice(&geometry.crowns),
                usage: w::BufferUsages::VERTEX,
            })
        });
        Self {
            geometry,
            vertex,
            index,
            count,
            crown,
        }
    }
    #[cfg(target_arch = "wasm32")]
    async fn streamed(
        device: &w::Device, queue: &w::Queue, geometry: Geometry,
        budget: &mut crate::browser_startup::Budget,
    ) -> Self {
        async fn upload(
            device: &w::Device, queue: &w::Queue, label: &str, usage: w::BufferUsages, data: &[u8],
            budget: &mut crate::browser_startup::Budget,
        ) -> w::Buffer {
            let buffer = device.create_buffer(&w::BufferDescriptor {
                label: Some(label), size: (data.len() as u64).max(4),
                usage: usage | w::BufferUsages::COPY_DST, mapped_at_creation: false,
            });
            budget.checkpoint().await;
            let mut offset = 0;
            for part in data.chunks(crate::browser_startup::SLICE) {
                queue.write_buffer(&buffer, offset, part);
                offset += part.len() as u64;
                budget.checkpoint().await;
            }
            buffer
        }
        let vertex = upload(device,queue,"world vertices",w::BufferUsages::VERTEX,
            bytemuck::cast_slice(&geometry.v),budget).await;
        let index = upload(device,queue,"indices",w::BufferUsages::INDEX,
            bytemuck::cast_slice(&geometry.i),budget).await;
        let crown = if geometry.crowns.is_empty() { None } else {
            Some(upload(device,queue,"instanced canopies",w::BufferUsages::VERTEX,
                bytemuck::cast_slice(&geometry.crowns),budget).await)
        };
        Self { count:geometry.i.len() as u32, geometry, vertex, index, crown }
    }
    fn visible(&self, matrix: Mat4, flatten: f32) -> bool {
        self.geometry
            .scaled_bounds(flatten)
            .is_some_and(|(a, b)| intersects(matrix, a, b))
    }
    fn crown_visible(&self, matrix: Mat4) -> bool {
        self.geometry
            .crown_bounds
            .is_some_and(|(a, b)| intersects(matrix, a, b))
    }
    fn draw_crowns<'a>(&'a self, pass: &mut w::RenderPass<'a>) {
        if let Some(b) = &self.crown {
            pass.set_vertex_buffer(0, b.slice(..));
            pass.draw(0..6 * CROWN_CARDS, 0..self.geometry.crowns.len() as u32);
        }
    }
    fn draw<'a>(&'a self, p: &mut w::RenderPass<'a>) {
        p.set_vertex_buffer(0, self.vertex.slice(..));
        p.set_index_buffer(self.index.slice(..), w::IndexFormat::Uint32);
        p.draw_indexed(0..self.count, 0, 0..1);
    }
}
fn uniform(d: &w::Device, label: &str, bytes: &[u8]) -> w::Buffer {
    d.create_buffer_init(&w::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
    })
}
fn group(d: &w::Device, l: &w::BindGroupLayout, entries: &[w::BindingResource]) -> w::BindGroup {
    d.create_bind_group(&w::BindGroupDescriptor {
        label: None,
        layout: l,
        entries: &entries
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, resource)| w::BindGroupEntry {
                binding: i as u32,
                resource,
            })
            .collect::<Vec<_>>(),
    })
}
fn layout(d: &w::Device, items: &[(w::ShaderStages, w::BindingType)]) -> w::BindGroupLayout {
    d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
        label: None,
        entries: &items
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, (visibility, ty))| w::BindGroupLayoutEntry {
                binding: i as u32,
                visibility,
                ty,
                count: None,
            })
            .collect::<Vec<_>>(),
    })
}
#[derive(Clone, Copy)]
enum Input {
    Mesh,
    Crown,
    Screen,
}
fn shader(d: &w::Device, name: &str, src: &'static str) -> w::ShaderModule {
    d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some(name),
        source: w::ShaderSource::Wgsl(src.into()),
    })
}
fn draw_pipe(
    d: &w::Device,
    name: &str,
    module: &w::ShaderModule,
    bind: &w::BindGroupLayout,
    formats: &[w::TextureFormat],
    input: Input,
    entries: (&str, Option<&str>),
) -> w::RenderPipeline {
    let pipe_layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label: Some(name),
        bind_group_layouts: &[bind],
        push_constant_ranges: &[],
    });
    let targets = formats
        .iter()
        .map(|f| {
            Some(w::ColorTargetState {
                format: *f,
                blend: None,
                write_mask: w::ColorWrites::ALL,
            })
        })
        .collect::<Vec<_>>();
    let vertices = [match input {
        Input::Crown => w::VertexBufferLayout {
            array_stride: std::mem::size_of::<Crown>() as u64,
            step_mode: w::VertexStepMode::Instance,
            attributes: &CANOPY_ATTRS,
        },
        _ => w::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: w::VertexStepMode::Vertex,
            attributes: if formats.is_empty() {
                &SHADOW_ATTRS
            } else {
                &ATTRS
            },
        },
    }];
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some(name),
        layout: Some(&pipe_layout),
        vertex: w::VertexState {
            module,
            entry_point: entries.0,
            compilation_options: Default::default(),
            buffers: if matches!(input, Input::Screen) {
                &[]
            } else {
                &vertices
            },
        },
        fragment: entries.1.map(|entry_point| w::FragmentState {
            module,
            entry_point,
            compilation_options: Default::default(),
            targets: &targets,
        }),
        primitive: w::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: (!matches!(input, Input::Screen)).then_some(w::DepthStencilState {
            format: DEP,
            depth_write_enabled: true,
            // A pass without colour targets renders a shadow cascade, the only orthographic, ordinary-depth view.
            depth_compare: if formats.is_empty() { w::CompareFunction::LessEqual } else { VIEW_DEPTH_COMPARE },
            stencil: Default::default(),
            bias: if formats.is_empty() {
                w::DepthBiasState {
                    constant: 1,
                    slope_scale: 1.2,
                    clamp: 0.,
                }
            } else {
                Default::default()
            },
        }),
        multisample: Default::default(),
        multiview: None,
    })
}
pub(crate) struct DeviceStage {
    device: w::Device,
    queue: w::Queue,
    config: Option<w::SurfaceConfiguration>,
    format: w::TextureFormat,
    adapter_name: String,
}

impl Renderer {
    pub async fn create(
        instance: &w::Instance,
        surface: Option<&w::Surface<'_>>,
        scene: &Scene,
        width: u32,
        height: u32,
    ) -> Result<(Self, Option<w::SurfaceConfiguration>)> {
        Self::create_with_alpha(instance,surface,scene,width,height,false).await
    }

    pub async fn create_with_alpha(
        instance: &w::Instance,
        surface: Option<&w::Surface<'_>>,
        scene: &Scene,
        width: u32,
        height: u32,
        transparent_sky: bool,
    ) -> Result<(Self, Option<w::SurfaceConfiguration>)> {
        let stage = Self::prepare_device(instance,surface,width,height,transparent_sky).await?;
        Self::create_unprepared_from_device(stage,scene,width,height,transparent_sky).await
    }

    pub(crate) async fn create_unprepared_from_device(
        stage: DeviceStage, scene: &Scene, width: u32, height: u32, transparent_sky: bool,
    ) -> Result<(Self, Option<w::SurfaceConfiguration>)> {
        Self::create_scene(stage,scene,width,height,transparent_sky,None).await
    }

    pub(crate) async fn prepare_device(
        instance: &w::Instance, surface: Option<&w::Surface<'_>>,
        width: u32, height: u32, transparent_sky: bool,
    ) -> Result<DeviceStage> {
        let ad = instance
            .request_adapter(&w::RequestAdapterOptions {
                power_preference: w::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: surface,
            })
            .await
            .context("no compatible GPU adapter")?;
        let info = ad.get_info();
        let adapter_name = format!("{:?}: {}", info.backend, info.name);
        let mut config = surface.and_then(|s| s.get_default_config(&ad, width, height));
        if transparent_sky && info.backend == w::Backend::BrowserWebGpu {
            if let Some(c) = &mut config {
                c.alpha_mode = w::CompositeAlphaMode::PreMultiplied;
            }
        }
        let format = config
            .as_ref()
            .map_or(w::TextureFormat::Rgba8UnormSrgb, |c| c.format);
        let (d, q) = ad
            .request_device(
                &w::DeviceDescriptor {
                    label: Some("campus GPU"),
                    required_features: w::Features::empty(),
                    required_limits: w::Limits::downlevel_webgl2_defaults()
                        .using_resolution(ad.limits()),
                },
                None,
            )
            .await?;
        if let (Some(s), Some(c)) = (surface, config.as_ref()) { s.configure(&d, c); }
        #[cfg(target_arch = "wasm32")]
        crate::browser_startup::Budget::new().mark("twinview:eager-device-ready");
        Ok(DeviceStage { device:d, queue:q, config, format, adapter_name })
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn create_prepared(
        stage: DeviceStage, scene: &Scene,
        width: u32, height: u32, transparent_sky: bool, assets: crate::scene::eager::Assets,
    ) -> Result<(Self, Option<w::SurfaceConfiguration>)> {
        Self::create_scene(stage,scene,width,height,transparent_sky,
            Some((assets.world,assets.night,assets.lake))).await
    }

    async fn create_scene(
        stage: DeviceStage, scene: &Scene, width: u32, height: u32, transparent_sky: bool,
        prepared: Option<(Geometry,NightGround,Option<WaterPlane>)>,
    ) -> Result<(Self, Option<w::SurfaceConfiguration>)> {
        let DeviceStage { device:d,queue:q,config,format,adapter_name } = stage;
        #[cfg(target_arch = "wasm32")]
        let mut work = prepared.as_ref().map(|_| crate::browser_startup::Budget::new());
        #[cfg(target_arch = "wasm32")]
        if let Some(work) = &work { work.mark("twinview:eager-gpu-start"); }
        let mut mats = [Mat::zeroed(); 64];
        for (j, m) in scene.manifest.materials.iter().enumerate() {
            let b = rgb(&m.base_color)?;
            let jc = rgb(m.pattern.joint_color.as_ref().unwrap_or(&m.base_color))?;
            let sz = m.pattern.size_m.unwrap_or([1., 1.]);
            let k = [
                "plain", "tile", "brick", "stone", "paving", "asphalt", "grass", "glass", "metal",
                "water", "foliage", "bark",
            ]
            .iter()
            .position(|s| *s == m.pattern.kind)
            .unwrap_or(0);
            mats[j] = Mat {
                base: [b[0], b[1], b[2], m.roughness],
                joint: [jc[0], jc[1], jc[2], m.metallic],
                size: [sz[0], sz[1], m.pattern.joint_m.unwrap_or(0.005), k as f32],
                extra: [
                    m.pattern.variation.unwrap_or(0.),
                    (m.emission.as_deref() == Some("room")) as u8 as f32,
                    0.,
                    0.,
                ],
            };
        }
        let palette = uniform(&d, "materials", bytemuck::cast_slice(&mats));
        let frame = uniform(&d, "frame", bytemuck::bytes_of(&Frame::zeroed()));
        let lights = [0, 1].map(|_| uniform(&d, "cascade", bytemuck::bytes_of(&ShadowFrame::zeroed())));
        let shadows =
            [0, 1].map(|_| texture(&d, "shadow atlas tile", SHADOW_SIZE, SHADOW_SIZE, DEP, true));
        let comp = d.create_sampler(&w::SamplerDescriptor {
            label: Some("shadow PCF"),
            compare: Some(w::CompareFunction::LessEqual),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let uni = w::BindingType::Buffer {
            ty: w::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let tex = |sample_type| w::BindingType::Texture {
            sample_type,
            view_dimension: w::TextureViewDimension::D2,
            multisampled: false,
        };
        let fr = w::ShaderStages::FRAGMENT;
        let vx = w::ShaderStages::VERTEX;
        let entity_flags=crate::scene::prepared::flags(scene,None);
        let entity_texture=d.create_texture(&w::TextureDescriptor{label:Some("building and room flags"),
            size:w::Extent3d{width:256,height:entity_flags.len() as u32 /256,depth_or_array_layers:1},
            format:w::TextureFormat::Rgba8Uint,usage:w::TextureUsages::TEXTURE_BINDING|w::TextureUsages::COPY_DST,
            dimension:w::TextureDimension::D2,mip_level_count:1,sample_count:1,view_formats:&[]});
        let entity_view=entity_texture.create_view(&Default::default());
        q.write_texture(entity_texture.as_image_copy(),bytemuck::cast_slice(&entity_flags),
            w::ImageDataLayout{offset:0,bytes_per_row:Some(1024),rows_per_image:None},entity_texture.size());
        let sf = layout(
            &d,
            &[
                (fr | vx, uni),
                (fr, uni),
                (fr, tex(w::TextureSampleType::Depth)),
                (fr, tex(w::TextureSampleType::Depth)),
                (
                    fr,
                    w::BindingType::Sampler(w::SamplerBindingType::Comparison),
                ),
                (fr, tex(w::TextureSampleType::Float { filterable: true })),
                (fr, w::BindingType::Sampler(w::SamplerBindingType::Filtering)),
                (vx,tex(w::TextureSampleType::Uint)),
                (fr, tex(w::TextureSampleType::Float { filterable: true })),
            ],
        );
        let sl = layout(&d, &[(vx, uni),(vx,tex(w::TextureSampleType::Uint))]);
        let pl = layout(
            &d,
            &[
                (fr, uni),
                (fr, tex(w::TextureSampleType::Float { filterable: true })),
                (fr, tex(w::TextureSampleType::Float { filterable: true })),
                (
                    fr,
                    w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                ),
                (fr, tex(w::TextureSampleType::Float { filterable: true })),
                (
                    fr,
                    w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                ),
            ],
        );
        let sh_group = [0, 1].map(|i| group(&d,&sl,&[lights[i].as_entire_binding(),w::BindingResource::TextureView(&entity_view)]));
        let tv = w::BindingResource::TextureView;
        let sp = w::BindingResource::Sampler;
        let (eager, lamp_ground, lake) = if let Some((geometry, night, lake)) = prepared {
            #[cfg(target_arch = "wasm32")]
            let eager = if let Some(work) = &mut work {
                work.mark("twinview:eager-mesh-upload-start");
                let batch = Batch::streamed(&d, &q, geometry, work).await;
                work.mark("twinview:eager-mesh-upload-end");
                batch
            } else {
                unreachable!("prepared GPU upload requires its budget")
            };
            #[cfg(not(target_arch = "wasm32"))]
            let eager = Batch::new(&d, geometry);
            (eager, night, lake)
        } else {
            let eager = Batch::new(&d, scene.gpu_geometry(None));
            let night = NightGround::build(&eager.geometry, &scene.manifest);
            (eager, night, scene.reflection_plane())
        };
        let lamp_field = d.create_texture(&w::TextureDescriptor {
            label: Some("road lamp illumination field"),
            size: w::Extent3d { width: lamp_ground.width, height: lamp_ground.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        fn lamp_rows(q: &w::Queue, texture: &w::Texture, rows: std::ops::Range<u32>, field: &[u8]) {
            let width = texture.size().width;
            let mut at = texture.as_image_copy();
            at.origin.y = rows.start;
            let data = &field[(rows.start*width) as usize..(rows.end*width) as usize];
            q.write_texture(at,data,w::ImageDataLayout {
                offset:0, bytes_per_row:Some(width), rows_per_image:None,
            }, w::Extent3d{width,height:rows.len() as u32,depth_or_array_layers:1});
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(work) = &mut work {
            work.mark("twinview:eager-light-field-start");
            let rows = (crate::browser_startup::SLICE as u32 / lamp_ground.width).max(1);
            for y in (0..lamp_ground.height).step_by(rows as usize) {
                lamp_rows(&q,&lamp_field,y..(y+rows).min(lamp_ground.height),&lamp_ground.field);
                work.checkpoint().await;
            }
            work.mark("twinview:eager-light-field-end");
        } else {
            lamp_rows(&q,&lamp_field,0..lamp_ground.height,&lamp_ground.field);
        }
        #[cfg(not(target_arch = "wasm32"))]
        lamp_rows(&q,&lamp_field,0..lamp_ground.height,&lamp_ground.field);
        let lamp_field = lamp_field.create_view(&Default::default());
        let lamp_sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let (ground_bake_size, ground_bake_pixels, ground_bake_mapping, ground_bake_grade) =
            if let Some(field) = &scene.manifest.baked_ground_light {
                (field.size(), field.pixels()?, field.mapping(), field.grade())
            } else {
                ([1, 1], vec![255, 0], [0.; 4], [0.; 4])
            };
        let ground_bake = d.create_texture(&w::TextureDescriptor {
            label: Some("baked ground sky visibility"),
            size: w::Extent3d { width: ground_bake_size[0], height: ground_bake_size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rg8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        q.write_texture(ground_bake.as_image_copy(), &ground_bake_pixels, w::ImageDataLayout {
            offset: 0, bytes_per_row: Some(ground_bake_size[0]*2), rows_per_image: None,
        }, ground_bake.size());
        let ground_bake_view = ground_bake.create_view(&Default::default());
        let surf_group = group(
            &d,
            &sf,
            &[
                frame.as_entire_binding(),
                palette.as_entire_binding(),
                tv(&shadows[0]),
                tv(&shadows[1]),
                sp(&comp),
                tv(&lamp_field),
                sp(&lamp_sampler),tv(&entity_view),
                tv(&ground_bake_view),
            ],
        );
        let hdr = texture(&d, "linear compressed radiance", width, height, RG, true);
        let nd = texture(&d, "normal and depth", width, height, RG, true);
        let depth = texture(&d, "depth", width, height, DEP, true);
        let point = d.create_sampler(&Default::default());
        let mirror = MirrorTargets::new(&d, width, height);
        let mirror_sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let post_group = group(
            &d,
            &pl,
            &[
                frame.as_entire_binding(),
                tv(&hdr),
                tv(&nd),
                sp(&point),
                tv(&mirror.view),
                sp(&mirror_sampler),
            ],
        );
        #[cfg(target_arch = "wasm32")]
        if let Some(work) = &mut work { work.mark("twinview:eager-pipelines-start"); work.checkpoint().await; }
        let surface_module = shader(
            &d,
            "surface and reflected materials",
            concat!(
                include_str!("frame.wgsl"),
                include_str!("night.wgsl"),
                include_str!("atmosphere.wgsl"),
                include_str!("crown.wgsl"),
                include_str!("building_view.wgsl"),
                include_str!("surface.wgsl")
            ),
        );

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let shadow_module = shader(
            &d,
            "cascade material cutouts",
            concat!(
                include_str!("crown.wgsl"),
                include_str!("building_view.wgsl"),
                include_str!("shadow.wgsl"),
            ),
        );

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let post_module = shader(
            &d,
            "tone and aerial perspective",
            concat!(
                include_str!("frame.wgsl"),
                include_str!("night.wgsl"),
                include_str!("atmosphere.wgsl"),
                include_str!("post.wgsl")
            ),
        );

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let shade = PassPipelines {
            mesh: draw_pipe(
                &d,
                "materials",
                &surface_module,
                &sf,
                &[RG, RG],
                Input::Mesh,
                ("vs", Some("fs")),
            ),
            crown: draw_pipe(
                &d,
                "canopy materials",
                &surface_module,
                &sf,
                &[RG, RG],
                Input::Crown,
                ("vs_crown", Some("fs")),
            ),
        };

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let shadow = PassPipelines {
            mesh: draw_pipe(
                &d,
                "solid shadow",
                &shadow_module,
                &sl,
                &[],
                Input::Mesh,
                ("vs", None),
            ),
            crown: draw_pipe(
                &d,
                "canopy shadow",
                &shadow_module,
                &sl,
                &[],
                Input::Crown,
                ("vs_crown", Some("fs_crown")),
            ),
        };

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let reflect = PassPipelines {
            mesh: draw_pipe(
                &d,
                "mirror surfaces",
                &surface_module,
                &sf,
                &[RG],
                Input::Mesh,
                ("vs_reflected", Some("fs_reflected")),
            ),
            crown: draw_pipe(
                &d,
                "mirror canopies",
                &surface_module,
                &sf,
                &[RG],
                Input::Crown,
                ("vs_reflected_crown", Some("fs_reflected")),
            ),
        };

        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let post = draw_pipe(
            &d,
            "resolve",
            &post_module,
            &pl,
            &[format],
            Input::Screen,
            ("vs", Some("fs")),
        );
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.checkpoint().await; }
        let overlays = OverlayGpu::new(&d, format, DEP);
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &mut work { w.mark("twinview:eager-pipelines-end"); w.checkpoint().await; }

        #[cfg(target_arch = "wasm32")]
        let night_lamps = if let Some(work) = &mut work {
            work.mark("twinview:eager-light-mesh-start");
            let lamps = if lamp_ground.count != 0 {
                Some(Batch::streamed(&d,&q,lamp_ground.mesh,work).await)
            } else { None };
            work.mark("twinview:eager-light-mesh-end");
            work.mark("twinview:eager-gpu-ready");
            lamps
        } else {
            (lamp_ground.count != 0).then(|| Batch::new(&d,lamp_ground.mesh))
        };
        #[cfg(not(target_arch = "wasm32"))]
        let night_lamps = (lamp_ground.count != 0).then(|| Batch::new(&d,lamp_ground.mesh));
        let detail = scene
            .loaded()
            .map(|id| (id, Batch::new(&d, scene.gpu_geometry(Some(id)))))
            .collect();
        Ok((
            Self {
                device: d,
                queue: q,
                adapter_name,
                format,
                eager,
                detail,
                entity_texture,entity_flags,
                overlays,
                overlay_routes: None,
                walk_vignette: 0.,
                presentation: [1.,0.,transparent_sky as u8 as f32,0.],
                frame,
                lights,
                shade,
                shadow,
                reflect,
                lake,
                post,
                sh_group,
                surf_group,
                post_layout: pl,
                post_group,
                shadows,
                hdr,
                nd,
                depth,
                point,
                mirror,
                mirror_sampler,
                width,
                height,
                presentation_size: (width, height),
                frame_budget: FrameBudget::default(),
                upscaler: None,
                scaled_color: None,
                last_depth: Mutex::new(None),
                visibility: OnceLock::new(),
                night_lamps,
                lamp_mapping: lamp_ground.mapping,
                ground_bake_mapping,
                ground_bake_grade,
                lamp_count: lamp_ground.count,
            },
            config,
        ))
    }
    pub fn reload(&mut self, s: &Scene) {
        let loaded_before = self.detail.len();
        self.refresh_flags(s);
        for id in s.loaded() {
            self.detail.entry(id).or_insert_with(|| Batch::new(&self.device,s.gpu_geometry(Some(id))));
        }
        self.refresh_routes(s,self.detail.len()>loaded_before);
    }
    fn refresh_flags(&mut self,s:&Scene){
        let next=crate::scene::prepared::flags(s,self.overlays.building());
        if self.entity_flags!=next {
            self.queue.write_texture(self.entity_texture.as_image_copy(),bytemuck::cast_slice(&next),
                w::ImageDataLayout{offset:0,bytes_per_row:Some(1024),rows_per_image:None},self.entity_texture.size());
            self.entity_flags=next;
        }
    }
    fn refresh_routes(&mut self,s:&Scene,more:bool){
        if more && self.overlays.route_tiles_changed(s) {
            if let Some(input) = &self.overlay_routes {
                // Keep the previous route if an exceptional newly surfaced
                // chunk would exceed the bounded GPU carrier budget.
                if let Ok(geometry) = RouteGeometry::new(s, input) {
                    self.overlays.set_routes(&self.device, geometry);
                }
            }
        }
    }

    /// Install existing WGS84 routing data, without changing cameras or routing.
    pub fn set_routes(&mut self, scene: &Scene, input: RouteInput) -> Result<()> {
        let routes = RouteGeometry::new(scene, &input)?;
        self.overlay_routes = routes.is_some().then_some(input);
        self.overlays.set_routes(&self.device, routes);
        Ok(())
    }

    /// Install a walking route using the same styles and depth-aware support as the regular overlay.
    /// Replacing only a turn marker does not rebuild or upload the route.
    pub fn set_walk_guide(&mut self, scene: &Scene, guide: Option<&GroundGuide>, style: Option<RouteStyle>) -> Result<()> {
        self.set_routes(scene, RouteInput {
            routes: guide.map_or_else(Vec::new, |g| vec![g.path.clone()]),
            chosen: 0, style,
        })?;
        if guide.is_none() { self.overlays.set_turn(&self.device,None); }
        Ok(())
    }

    /// Use the controller's one camera for drawing and retain just its presentation data.
    /// Passing None restores the normal resolve and removes the next-turn point.
    pub fn set_walk_presentation(&mut self, frame: Option<&WalkFrame>) {
        self.walk_vignette = frame.map_or(0., |f| f.vignette.clamp(0.,0.10));
        let marker = frame.and_then(|f| f.next_turn)
            .map(|p| p.position_m.map(|v| v as f32))
            .filter(|xyz| xyz.iter().all(|v| v.is_finite()))
            .map(|[x,y,z]| [x,y,z + 0.034]);
        self.overlays.set_turn(&self.device,marker);
    }

    /// Pass display zoom and physical pixels per logical pixel independently of Camera.
    pub fn set_route_view(&mut self, zoom: f32, pixel_ratio: f32) -> Result<()> {
        self.overlays.set_route_view(zoom, pixel_ratio)
    }

    /// Replace the canonical shell while a model.json floor is open. Explicit
    /// hidden IDs and existing detail residency remain independent.
    pub fn set_floor(&mut self, scene: &Scene, input: Option<FloorInput>) -> Result<()> {
        let next = self.prepare_floor(scene, input)?;
        self.install_floor(scene, next);
        Ok(())
    }

    pub(crate) fn prepare_floor(&self, scene: &Scene, input: Option<FloorInput>) -> Result<Option<FloorMesh>> {
        let mut next = input.map(|floor| FloorMesh::new(scene, floor)).transpose()?;
        if let Some((next, old)) = next.as_mut().zip(self.overlays.floor.as_ref()) {
            next.restore_view(old);
        }
        Ok(next)
    }

    pub(crate) fn install_floor(&mut self, scene: &Scene, next: Option<FloorMesh>) {
        let before = self.overlays.building();
        self.overlays.set_floor(&self.device, next);
        let after = self.overlays.building();
        if before != after { self.refresh_flags(scene); }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn current_floor(&self) -> Option<&FloorMesh> {
        self.overlays.floor.as_ref()
    }

    /// Animate an installed floor by adjusting heights/opacity only, without
    /// re-triangulating or re-uploading its geometry.
    pub fn set_floor_view(&mut self, lift: f32, lid: f32, base_m: Option<f32>) -> Result<()> {
        if let Some(floor) = self.overlays.floor.as_mut() {
            floor.set_view(lift, lid, base_m)?;
        } else {
            anyhow::ensure!((0. ..=1.).contains(&lift) && (0. ..=1.).contains(&lid)
                && base_m.is_none_or(|v| v.is_finite() && v >= 0.),
                "invalid floor presentation");
        }
        Ok(())
    }
    pub fn floor_room_height(&self) -> Option<f32> {
        self.overlays.floor.as_ref().map(FloorMesh::room_height)
    }

    pub fn set_building_view(&mut self, flatten: f32, fade: f32) -> Result<()> {
        anyhow::ensure!((0.0..=1.0).contains(&flatten) && (0.0..=1.0).contains(&fade),
            "flatten and fade must be within [0, 1]");
        self.presentation[0] = flatten;
        self.presentation[1] = fade;
        Ok(())
    }
    /// A cut-away floor replaces the building shell, so it has no visible roof label.
    pub fn building_top(&self, scene: &Scene, id: u16) -> Option<[f32; 3]> {
        if self.overlays.building() == Some(id) {
            return None;
        }
        scene.building_top(id, self.presentation[0])
    }

    fn batches(&self) -> impl Iterator<Item = &Batch> {
        std::iter::once(&self.eager).chain(self.detail.values())
    }
    pub fn triangles(&self) -> u64 {
        self.batches()
            .map(|b| b.count as u64 / 3 + b.geometry.crowns.len() as u64 * 2 * CROWN_CARDS as u64)
            .sum()
    }
    pub fn detail_in_view(&self, id: usize, cam: &Camera) -> bool {
        self.detail.get(&id).is_some_and(|b| b.visible(cam.vp(),self.presentation[0]))
    }
    pub fn pick(&self, cam: &Camera, x: f32, y: f32) -> Option<u16> {
        self.pick_entity(cam, x, y).map(|h| h.building)
    }
    fn pick_world(&self, cam: &Camera, x: f32, y: f32) -> Option<EntityHit> {
        let vp = cam.vp();
        let flatten = self.presentation[0];
        self.batches()
            .filter(|b| b.visible(vp, flatten))
            .filter_map(|b| b.geometry.ray_hit(cam,x,y,flatten,true,|id,coarse|{
                let flags=self.entity_flags[id.wrapping_add(1) as usize][0];
                flags&2 == 0 && (!coarse || flags&1 == 0)
            }))
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }
    fn pick_floor(&self, cam: &Camera, x: f32, y: f32, world: Option<EntityHit>)
        -> Option<(&FloorMesh, f32, Option<u32>)>
    {
        let floor = self.overlays.floor.as_ref()?;
        let (distance, id) = floor.hit(cam, x, y)?;
        world.is_none_or(|hit| distance <= hit.distance).then_some((floor, distance, id))
    }
    pub fn pick_entity(&self, cam: &Camera, x: f32, y: f32) -> Option<EntityHit> {
        let world = self.pick_world(cam, x, y);
        if let Some((f, distance, id)) = self.pick_floor(cam, x, y, world) {
            return Some(EntityHit { building: f.building,
                room: id.and_then(|i| f.canonical_rooms[i as usize]), distance });
        }
        world.filter(|h| h.building != u16::MAX)
    }
    /// Same normalized top-left coordinates as `pick_entity`. The room ID
    /// may come from the model.json floor rather than the pack's façade table.
    pub fn pick_overlay_entity(&self, scene: &Scene, cam: &Camera, x: f32, y: f32) -> Option<PickedEntity> {
        if !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) {
            return None;
        }
        let world = self.pick_world(cam, x, y);
        if let Some((floor, _, room)) = self.pick_floor(cam, x, y, world) {
            return Some(floor.entity(room));
        }
        let world = world.filter(|h| h.building != u16::MAX)?;
        Some(PickedEntity {
            building: scene.manifest.buildings.get(world.building as usize)?.clone(),
            room: world.room.and_then(|i| scene.manifest.rooms.get(i as usize)).cloned(),
        })
    }
    /// Same normalized top-left coordinates as the regular picker. At eye level
    /// only a visible, registered panel can identify a room; wall hits retain the building.
    pub fn pick_walk_entity(&self, scene: &Scene, world: &WalkWorld, frame: &WalkFrame,
                            x: f32, y: f32) -> Option<PickedEntity> {
        if !(0. ..=1.).contains(&x) || !(0. ..=1.).contains(&y) { return None; }
        let cam = &frame.camera;
        if frame.first_person_weight < 0.5 {
            return self.pick_overlay_entity(scene,cam,x,y);
        }
        let primary = self.pick_world(cam,x,y);
        let floor = self.pick_floor(cam,x,y,primary);
        if let Some(layer) = frame.support.as_ref().and_then(|s| world.layer(s)) {
            let model = crate::camera::CameraModel::from_scene(scene).ok()?;
            let v = crate::camera::Viewport::pixels(cam.width,cam.height);
            if let Some((origin, ray)) = model.local_ray(cam,v,[v.width*f64::from(x),v.height*f64::from(y)]) {
                let forward = Quat::from_array(cam.quaternion).normalize() * Vec3::NEG_Z;
                let unit = glam::DVec3::from_array(ray);
                let dot = unit.dot(glam::DVec3::from_array(forward.to_array().map(f64::from))).max(0.1);
                let near_distance = f64::from(cam.near_m()) / dot;
                let limit = floor.map(|(_,depth,_)| depth).or_else(|| primary.map(|hit| hit.distance))
                    .map_or(20., |depth| (f64::from(depth) + near_distance + 0.025).min(20.));
                if let Some((door,_)) = world.hit_door(layer,glam::DVec3::from_array(origin),unit,limit) {
                    return Some(PickedEntity { building:door.floor.building.clone(), room:Some(door.room.clone()) });
                }
            }
        }
        self.pick_overlay_entity(scene,cam,x,y).map(|mut hit| { hit.room = None; hit })
    }

    pub fn geometry_budget(&self) -> GeometryBudget {
        let mut sum = GeometryBudget::default();
        for b in self.batches() {
            sum.merge(b.geometry.budget());
        }
        sum
    }
    pub fn lake_plane(&self) -> Option<WaterPlane> {
        self.lake
    }
    pub fn mirror_buffer(&self, cam: &Camera) -> Option<&w::Texture> {
        self.visible_lake(cam, cam.vp()).map(|_| &self.mirror.color)
    }
    fn visible_lake(&self, cam: &Camera, vp: Mat4) -> Option<WaterPlane> {
        self.lake
            .filter(|p| cam.position[2] > p.level + 0.05 && intersects(vp, p.min, p.max))
    }
    fn draw_pass<'a>(
        &'a self,
        p: &mut w::RenderPass<'a>,
        parts: &'a PassPipelines,
        matrix: Mat4,
        clip_z: f32,
    ) -> u32 {
        let mut count = 0;
        p.set_pipeline(&parts.mesh);
        for b in self.batches().filter(|b| {
            b.count > 0
                && b.geometry.scaled_bounds(self.presentation[0])
                    .is_some_and(|(lo, hi)| hi.z >= clip_z && intersects(matrix,lo,hi))
        }) {
            b.draw(p);
            count += 1;
        }
        p.set_pipeline(&parts.crown);
        for b in self.batches().filter(|b| {
            b.crown_visible(matrix)
                && b.geometry
                    .crown_bounds
                    .is_some_and(|(_, hi)| hi.z >= clip_z)
        }) {
            b.draw_crowns(p);
            count += 1;
        }
        count
    }
    fn draw_lamps<'a>(&'a self, pass: &mut w::RenderPass<'a>, pipe: &'a w::RenderPipeline,
                           matrix: Mat4, solar_height: f32) -> u32 {
        // Inferred emitters are presentation-only; leave daytime imagery unchanged.
        if solar_height >= 0.022 { return 0; }
        let Some(lamps) = &self.night_lamps else { return 0; };
        if !lamps.visible(matrix, 1.) { return 0; }
        pass.set_pipeline(pipe);
        lamps.draw(pass);
        1
    }
    /// Resize the host's presentation, not its adaptive raster scale.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.presentation_size = (width, height);
        self.resize_raster();
    }

    /// Interactive hosts call this once per presented frame, with the
    /// monotonic frame-start timestamp. Offline/reference renders stay at 1:1.
    pub fn observe_frame(&mut self, start_ms: f64) {
        let previous_scale = self.frame_budget.scale();
        if self.frame_budget.observe(start_ms) != previous_scale {
            self.resize_raster();
        }
    }

    pub fn reset_frame_timing(&mut self) {
        self.frame_budget.reset_timing();
    }

    pub fn raster_size(&self) -> (u32, u32) { (self.width, self.height) }

    /// Render-attachment bytes, including fixed shadows, excluding the
    /// swapchain and driver allocation padding. Not total device memory.
    pub fn render_target_bytes(&self) -> u64 {
        let pixels = u64::from(self.width) * u64::from(self.height);
        let mirror_pixels = u64::from(self.width.div_ceil(2)) * u64::from(self.height.div_ceil(2));
        let shadow_pixels = u64::from(SHADOW_SIZE).pow(2) * 2;
        let scaled_bpp = if self.scaled_color.is_some() { self.format.block_copy_size(None).unwrap_or(4) } else { 0 };
        pixels * (12 + u64::from(scaled_bpp)) + mirror_pixels * 8 + shadow_pixels * 4
    }

    fn resize_raster(&mut self) {
        let (width, height) = raster_size(self.presentation_size.0, self.presentation_size.1, self.frame_budget.scale());
        let scaled = (width, height) != self.presentation_size;
        if self.width == width && self.height == height && self.scaled_color.is_some() == scaled {
            return;
        }
        self.width = width;
        self.height = height;
        self.scaled_color = scaled.then(|| {
            self.upscaler.get_or_insert_with(|| Upscaler::new(&self.device, self.format))
                .target(&self.device, self.format, width, height)
        });
        *self.last_depth.get_mut().unwrap() = None;
        let d = &self.device;
        self.hdr = texture(d, "radiance", width, height, RG, true);
        self.nd = texture(d, "normal depth", width, height, RG, true);
        self.depth = texture(d, "depth", width, height, DEP, true);
        self.mirror = MirrorTargets::new(d, width, height);
        self.post_group = group(
            d,
            &self.post_layout,
            &[
                self.frame.as_entire_binding(),
                w::BindingResource::TextureView(&self.hdr),
                w::BindingResource::TextureView(&self.nd),
                w::BindingResource::Sampler(&self.point),
                w::BindingResource::TextureView(&self.mirror.view),
                w::BindingResource::Sampler(&self.mirror_sampler),
            ],
        );
    }
    /// Set post-processing style without changing physical scene lighting.
    pub fn set_grade(&mut self, grade: Grade) {
        self.presentation[3] = f32::from(grade == Grade::Dark);
    }
    pub fn night_lamp_count(&self) -> usize {
        self.lamp_count
    }
    /// World XYZ in campus metres, against the most recently submitted scene.
    /// Query results follow input order. At most two batches can be in flight.
    pub fn query_visibility(&self, points: &[[f32; 3]]) -> Result<VisibilityQuery> {
        anyhow::ensure!(points.len() <= MAX_VISIBILITY_POINTS, "visibility batch exceeds {MAX_VISIBILITY_POINTS} points");
        let frame = self.last_depth.lock().unwrap();
        match (*frame, points.is_empty()) {
            (Some(shot), false) => self.visibility.get_or_init(|| Visibility::new(&self.device))
                .submit(&self.device, &self.queue, &self.depth, shot, points),
            _ => Ok(VisibilityQuery::absent(points.len())),
        }
    }
    pub fn draw(&self, target: &w::TextureView, cam: &Camera, sun: Vec3, anim: f32) -> u32 {
        // Queue ordering keeps the sampled texture and camera snapshot paired.
        let mut last_depth = self.last_depth.lock().unwrap();
        let vp = cam.vp();
        let eye: Vec3 = cam.position.into();
        let dir = Quat::from_array(cam.quaternion).normalize() * Vec3::NEG_Z;
        let light = if sun.z < 0.025 {
            Vec3::new(sun.x, sun.y, 0.025).normalize()
        } else {
            sun
        };
        let up = if light.z.abs() > 0.97 {
            Vec3::Y
        } else {
            Vec3::Z
        };
        let aspect = cam.width as f32 / cam.height as f32;
        let tan_y = (cam.fov_v_deg.to_radians() * 0.5).tan();
        let split = (100.0 + eye.z.max(0.0) * 0.95).clamp(100.0, 520.0);
        let overlap = (split * 0.12).max(15.0);
        let far = (eye.z.max(0.0) * 2.4 + 800.0).clamp(850.0, 2200.0);
        let rot = Mat4::look_at_rh(Vec3::ZERO, -light, up);
        let shadow = [(0.5, split + overlap), (split - overlap, far)].map(|(a, b)| {
            // Fit a stabilized square over the 8 receiver-frustum corners.
            let middle = (a + b) * 0.5;
            let r = ((b * tan_y).powi(2) * (1.0 + aspect * aspect) + (b - middle).powi(2)).sqrt();
            // Square fit remains stable during rotation; soften edges while allowing off-screen casters.
            let r = (r * 1.06).ceil();
            let ctr = rot.transform_point3(eye + dir * middle);
            let texel = 2.0 * r / SHADOW_SIZE as f32;
            let snapped = rot.inverse().transform_point3(Vec3::new(
                (ctr.x / texel).round() * texel,
                (ctr.y / texel).round() * texel,
                ctr.z,
            ));
            // Depth runs upstream enough to retain e.g. a building just outside the framing.
            let light_offset = r + 200.0;
            (
                Mat4::orthographic_rh(-r, r, -r, r, 0.1, 2.0 * light_offset)
                    * Mat4::look_at_rh(snapped + light * light_offset, snapped, up),
                texel,
            )
        });
        let lake = self.visible_lake(cam, vp);
        let reflected_vp = lake.map_or(Mat4::IDENTITY, |p| p.view_projection(vp));
        self.queue.write_buffer(
            &self.frame,
            0,
            bytemuck::bytes_of(&Frame {
                vp: vp.to_cols_array(),
                inv: vp.inverse().to_cols_array(),
                near: shadow[0].0.to_cols_array(),
                far: shadow[1].0.to_cols_array(),
                reflected_vp: reflected_vp.to_cols_array(),
                eye: eye.extend(1.).to_array(),
                sun: sun.extend(0.).to_array(),
                view: dir.extend(self.walk_vignette).to_array(),
                cascade: [split, overlap, 1.0 / SHADOW_SIZE as f32, far],
                shadow_texel_m: [shadow[0].1, shadow[1].1, 0., 0.],
                water: lake.map_or([0.; 4], |p| [p.level, 1., 0., 0.]),
                presentation: self.presentation,
                lamp_mapping: self.lamp_mapping,
                ground_bake_mapping: self.ground_bake_mapping,
                ground_bake_grade: self.ground_bake_grade,
                depth_encoding: [cam.depth_log2(), 0., 0., 0.],
                screen: [
                    self.width as f32,
                    self.height as f32,
                    anim,
                    (!self.format.is_srgb()) as u8 as f32,
                ],
            }),
        );
        let mut e = self.device.create_command_encoder(&Default::default());
        let op = |x| w::Operations {
            load: w::LoadOp::Clear(x),
            store: w::StoreOp::Store,
        };
        let depth = |view, far| w::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(w::Operations {
                load: w::LoadOp::Clear(far),
                store: w::StoreOp::Store,
            }),
            stencil_ops: None,
        };
        let color = self.scaled_color.as_ref().map_or(target, |scaled| &scaled.view);
        let mut draws = 1; // full-screen resolve
        for j in 0..2 {
            self.queue.write_buffer(
                &self.lights[j],
                0,
                bytemuck::bytes_of(&ShadowFrame {
                    vp:shadow[j].0.to_cols_array(),
                    presentation:self.presentation,
                }),
            );
            let mut p = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("cascade"),
                color_attachments: &[],
                depth_stencil_attachment: Some(depth(&self.shadows[j], 1.)),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_bind_group(0, &self.sh_group[j], &[]);
            if sun.z >= -0.008 {
                draws += self.draw_pass(&mut p, &self.shadow, shadow[j].0, f32::NEG_INFINITY);
            }
        }
        if let Some(p) = lake {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("planar lake reflection"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &self.mirror.view,
                    resolve_target: None,
                    ops: op(w::Color::TRANSPARENT),
                })],
                depth_stencil_attachment: Some(depth(&self.mirror.depth, Camera::FAR_DEPTH)),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.surf_group, &[]);
            draws += self.draw_pass(&mut pass, &self.reflect, reflected_vp, p.level + 0.019);
            if self.night_lamps.as_ref().and_then(|b| b.geometry.bounds).is_some_and(|(_,hi)| hi.z>=p.level+0.019) {
                draws += self.draw_lamps(&mut pass, &self.reflect.mesh, reflected_vp, sun.z);
            }
        }
        // WebGL 2 forbids drawBuffers([COLOR_ATTACHMENT1]) without a NONE slot 0.
        // Clear the second MRT as attachment 0, then load it in the geometry pass.
        {
            let _clear = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("clear normal/depth"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &self.nd,
                    resolve_target: None,
                    ops: op(w::Color::WHITE),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
        }
        {
            let mut p = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("opaque geometry"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment {
                        view: &self.hdr,
                        resolve_target: None,
                        ops: op(w::Color::TRANSPARENT),
                    }),
                    Some(w::RenderPassColorAttachment {
                        view: &self.nd,
                        resolve_target: None,
                        ops: w::Operations {
                            load: w::LoadOp::Load,
                            store: w::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(depth(&self.depth, Camera::FAR_DEPTH)),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_bind_group(0, &self.surf_group, &[]);
            draws += self.draw_pass(&mut p, &self.shade, vp, f32::NEG_INFINITY);
            draws += self.draw_lamps(&mut p, &self.shade.mesh, vp, sun.z);
        }
        {
            let mut p = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("SSAO + bloom + AA + filmic output"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: color,
                    resolve_target: None,
                    ops: op(w::Color::BLACK),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_pipeline(&self.post);
            p.set_bind_group(0, &self.post_group, &[]);
            p.draw(0..3, 0..1);
        }
        if self.overlays.active() {
            self.overlays.prepare(&self.queue, cam, sun, (self.width, self.height));
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("draped routes and selected floor"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: color, resolve_target: None,
                    ops: w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            draws += self.overlays.draw(&mut pass);
        }
        if let Some((scaled, upscaler)) = self.scaled_color.as_ref().zip(self.upscaler.as_ref()) {
            let mut p = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("bilinear presentation upscale"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    ops: op(w::Color::TRANSPARENT),
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            p.set_pipeline(&upscaler.pipeline);
            p.set_bind_group(0, &scaled.group, &[]);
            p.draw(0..3, 0..1);
            draws += 1;
        }
        self.queue.submit(Some(e.finish()));
        *last_depth = Some(PresentedDepth { vp, eye });
        draws
    }
}

#[cfg(target_arch="wasm32")]
#[path="gpu_upload.rs"]
pub(crate) mod upload;
