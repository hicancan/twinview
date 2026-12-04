//! Depth-tested author overlays. Both backends use the same pass and palettes.
use crate::{
    overlay::{
        FloorMesh, FloorVertex, RouteGeometry, RoutePaint, RouteSegment, RouteVertex, LID_VISIBLE,
        ROUTE_PAINTS,
    },
    scene::Camera,
};
use anyhow::{ensure, Result};
use bytemuck::{Pod, Zeroable};
use wgpu::{self as w, util::DeviceExt};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Frame {
    vp: [f32; 16],
    floor: [[f32; 4]; 5],
    pixels: [f32; 4],
    light: [f32; 4],
    light_color: [f32; 4],
}
const FLOOR_ATTRS: [w::VertexAttribute; 5] = w::vertex_attr_array![
    0=>Float32x2,1=>Float32x3,2=>Uint32,3=>Uint32,4=>Float32x3
];
const ROUTE_ATTRS: [w::VertexAttribute; 3] = w::vertex_attr_array![
    0=>Float32x3,1=>Float32x3,2=>Float32x3
];

const INDOOR_ATTRS: [w::VertexAttribute; 2] = w::vertex_attr_array![
    0=>Float32x3,1=>Float32x3
];

struct Vertices {
    buffer: w::Buffer,
    count: u32,
}

impl Vertices {
    fn new<T: Pod>(device: &w::Device, data: &[T]) -> Option<Self> {
        (!data.is_empty()).then(|| Self {
            count: data.len() as u32,
            buffer: device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: Some("overlay vertices"),
                contents: bytemuck::cast_slice(data),
                usage: w::BufferUsages::VERTEX,
            }),
        })
    }
    fn bind<'a>(&'a self, pass: &mut w::RenderPass<'a>) {
        pass.set_vertex_buffer(0, self.buffer.slice(..));
    }
}

struct GpuRoute {
    vertices: [Option<Vertices>; 2],
    inside: [Option<Vertices>; 2],
    paint: RoutePaint,
    scope: [f64; 4],
    tiles: Vec<usize>,
}

pub(crate) struct OverlayGpu {
    floor_pipeline: w::RenderPipeline,
    lid_depth: w::RenderPipeline,
    lid_blend: w::RenderPipeline,
    route_pipeline: w::RenderPipeline,
    indoor_pipeline: w::RenderPipeline,
    frame: w::Buffer,
    paint_buffers: [w::Buffer; ROUTE_PAINTS],
    groups: [w::BindGroup; ROUTE_PAINTS],
    format_srgb: bool,
    route: Option<GpuRoute>,
    turn: Option<([f32; 3], Vertices)>,
    floor_vertices: Option<Vertices>,
    pub floor: Option<FloorMesh>,
    zoom: f32,
    pixel_ratio: f32,
}
impl OverlayGpu {
    pub fn new(device: &w::Device, format: w::TextureFormat, depth: w::TextureFormat) -> Self {
        let module = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("draped routes and floor slices"),
            source: w::ShaderSource::Wgsl(include_str!("overlay.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("campus overlays"),
            entries: &[
                binding(0, w::ShaderStages::VERTEX_FRAGMENT),
                binding(1, w::ShaderStages::VERTEX_FRAGMENT),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("campus overlays"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let make = |label,
                    vertex,
                    fragment,
                    attrs,
                    stride,
                    instanced,
                    floor: bool,
                    write_depth,
                    depth_compare,
                    write_mask| {
            device.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: w::VertexState {
                    module: &module,
                    entry_point: vertex,
                    buffers: &[w::VertexBufferLayout {
                        array_stride: stride,
                        step_mode: if instanced {
                            w::VertexStepMode::Instance
                        } else {
                            w::VertexStepMode::Vertex
                        },
                        attributes: attrs,
                    }],
                    compilation_options: Default::default(),
                },
                fragment: Some(w::FragmentState {
                    module: &module,
                    entry_point: fragment,
                    targets: &[Some(w::ColorTargetState {
                        format,
                        blend: Some(w::BlendState::ALPHA_BLENDING),
                        write_mask,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: w::PrimitiveState {
                    cull_mode: floor.then_some(w::Face::Back),
                    ..Default::default()
                },
                depth_stencil: Some(w::DepthStencilState {
                    format: depth,
                    depth_write_enabled: write_depth,
                    depth_compare,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview: None,
            })
        };
        let floor = |label, write_depth, compare, mask| {
            make(
                label,
                "floor_vertex",
                "floor_fragment",
                FLOOR_ATTRS.as_slice(),
                std::mem::size_of::<FloorVertex>() as u64,
                false,
                true,
                write_depth,
                compare,
                mask,
            )
        };
        let floor_pipeline = floor(
            "interior floor slice",
            true,
            crate::gpu::VIEW_DEPTH_COMPARE,
            w::ColorWrites::ALL,
        );
        let lid_depth = floor(
            "floor lid depth",
            true,
            crate::gpu::VIEW_DEPTH_COMPARE,
            w::ColorWrites::empty(),
        );
        let lid_blend = floor(
            "floor lid blend",
            false,
            w::CompareFunction::Equal,
            w::ColorWrites::ALL,
        );
        let route_pipeline = make(
            "terrain route stroke",
            "route_vertex",
            "route_fragment",
            ROUTE_ATTRS.as_slice(),
            std::mem::size_of::<RouteVertex>() as u64,
            false,
            false,
            false,
            crate::gpu::VIEW_DEPTH_COMPARE,
            w::ColorWrites::ALL,
        );
        let indoor_pipeline = make(
            "indoor route stroke",
            "indoor_vertex",
            "indoor_fragment",
            INDOOR_ATTRS.as_slice(),
            std::mem::size_of::<RouteSegment>() as u64,
            true,
            false,
            false,
            crate::gpu::VIEW_DEPTH_COMPARE,
            w::ColorWrites::ALL,
        );
        let uniform = |data| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: Some("overlay uniform"),
                contents: data,
                usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            })
        };
        let blank = Frame::zeroed();
        let no_paint = [0f32; 4];
        let frame = uniform(bytemuck::bytes_of(&blank));
        let paint_buffers = std::array::from_fn(|_| uniform(bytemuck::bytes_of(&no_paint)));
        let groups = std::array::from_fn(|i| {
            device.create_bind_group(&w::BindGroupDescriptor {
                label: Some("overlay style"),
                layout: &layout,
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: frame.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: paint_buffers[i].as_entire_binding(),
                    },
                ],
            })
        });
        Self {
            floor_pipeline,
            lid_depth,
            lid_blend,
            route_pipeline,
            indoor_pipeline,
            frame,
            paint_buffers,
            groups,
            format_srgb: format.is_srgb(),
            route: None,
            turn: None,
            floor_vertices: None,
            floor: None,
            zoom: 17.2,
            pixel_ratio: 1.,
        }
    }

    pub fn building(&self) -> Option<u16> {
        self.floor.as_ref().map(|f| f.building)
    }
    pub fn set_floor(&mut self, device: &w::Device, mesh: Option<FloorMesh>) {
        self.floor_vertices = mesh
            .as_ref()
            .and_then(|m| Vertices::new(device, &m.vertices));
        self.floor = mesh;
    }
    pub fn set_routes(&mut self, device: &w::Device, routes: Option<RouteGeometry>) {
        self.route = routes.map(|geo| GpuRoute {
            vertices: geo.vertices.each_ref().map(|v| Vertices::new(device, v)),
            inside: geo.inside.each_ref().map(|v| Vertices::new(device, v)),
            paint: geo.paint,
            scope: geo.scope,
            tiles: geo.tiles,
        });
    }

    pub fn set_turn(&mut self, device: &w::Device, position: Option<[f32; 3]>) {
        if self.turn.as_ref().map(|t| t.0) != position {
            self.turn = position.and_then(|p| {
                // A zero-length line uses the shared antialiased end cap.
                let cap = [RouteSegment { start:p, end:p }];
                Vertices::new(device,&cap).map(|v| (p,v))
            });
        }
    }

    pub fn route_tiles_changed(&self, scene: &crate::scene::Scene) -> bool {
        self.route.as_ref().is_some_and(|r| r.tiles != scene.overlay_walk_tiles(r.scope))
    }

    pub fn set_route_view(&mut self, zoom: f32, pixel_ratio: f32) -> Result<()> {
        ensure!(
            zoom.is_finite() && pixel_ratio.is_finite() && pixel_ratio > 0. && pixel_ratio <= 8.,
            "invalid route viewport zoom or pixel ratio"
        );
        self.zoom = zoom;
        self.pixel_ratio = pixel_ratio;
        Ok(())
    }

    pub fn active(&self) -> bool {
        self.floor_vertices.is_some()
            || self
                .route
                .as_ref()
                .is_some_and(|r| r.vertices.iter().chain(&r.inside).any(Option::is_some))
    }

    pub fn prepare(&self, queue: &w::Queue, camera: &Camera, sun: glam::Vec3, raster: (u32, u32)) {
        let sun_alt = sun.z.clamp(-1., 1.).asin().to_degrees();
        let dark = (8. - sun_alt) / 13. > 0.55;
        let angle = (90. - sun_alt.max(10.)).clamp(16., 34.).to_radians();
        let dir = sun.truncate().normalize_or_zero() * angle.sin();
        let intensity = if dark || sun_alt <= 0. { 0.26 } else { 0.20 };
        let light_color = if (0. ..14.).contains(&sun_alt) && sun_alt > 0. {
            [1., 227. / 255., 196. / 255., 0.]
        } else {
            [1., 1., 1., 0.]
        };
        let frame = Frame {
            vp: camera.vp().to_cols_array(),
            floor: self.floor.as_ref().map_or([[0.; 4]; 5], FloorMesh::heights),
            pixels: [
                raster.0 as f32,
                raster.1 as f32,
                self.format_srgb as u8 as f32,
                self.floor.as_ref().map_or(0., |f| f.building_base),
            ],
            light: [dir.x, dir.y, angle.cos(), intensity],
            light_color,
        };
        queue.write_buffer(&self.frame, 0, bytemuck::bytes_of(&frame));
        if let Some(r) = &self.route {
            // Existing studev palette switches when (8 - altitude) / 13 > .55.
            for (buffer, rgba) in
                self.paint_buffers
                    .iter()
                    .zip(r.paint.values(dark, self.zoom, self.pixel_ratio * raster.1 as f32 / camera.height as f32))
            {
                queue.write_buffer(buffer, 0, bytemuck::bytes_of(&rgba));
            }
        }
    }

    pub fn draw<'a>(&'a self, pass: &mut w::RenderPass<'a>) -> u32 {
        let mut count = 0;
        if let Some((f, v)) = self.floor.as_ref().zip(self.floor_vertices.as_ref()) {
            pass.set_pipeline(&self.floor_pipeline);
            pass.set_bind_group(0, &self.groups[0], &[]);
            v.bind(pass);
            // Opaque floor written before the fading lid. The remaining
            // transparency is visual only; the still-visible lid occludes hits.
            pass.draw(0..f.solid_count, 0..1);
            count += 1;
            if f.lid >= 1. {
                pass.draw(f.solid_count..v.count, 0..1);
                count += 1;
            } else if f.lid > LID_VISIBLE {
                // Only the nearest surface contributes alpha, including in
                // concave shells. Interior walls cannot darken the lid twice.
                pass.set_pipeline(&self.lid_depth);
                pass.draw(f.solid_count..v.count, 0..1);
                pass.set_pipeline(&self.lid_blend);
                pass.draw(f.solid_count..v.count, 0..1);
                count += 2;
            }
        }
        if let Some(r) = &self.route {
            for (i, j) in [(0, 0), (1, 1), (2, 1)] {
                if let Some(v) = &r.vertices[j] {
                    pass.set_pipeline(&self.route_pipeline);
                    pass.set_bind_group(0, &self.groups[i], &[]);
                    v.bind(pass);
                    pass.draw(0..v.count, 0..1);
                    count += 1;
                }
                if let Some(v) = &r.inside[j] {
                    pass.set_pipeline(&self.indoor_pipeline);
                    pass.set_bind_group(0, &self.groups[i], &[]);
                    v.bind(pass);
                    pass.draw(0..6, 0..v.count);
                    count += 1;
                }
            }
            if let Some((_, marker)) = &self.turn {
                // Use the selected route's existing casing color as the turn point.
                pass.set_pipeline(&self.indoor_pipeline);
                pass.set_bind_group(0,&self.groups[1],&[]);
                marker.bind(pass);
                pass.draw(0..6,0..1);
                count += 1;
            }
        }
        count
    }
}

fn binding(binding: u32, visibility: w::ShaderStages) -> w::BindGroupLayoutEntry {
    w::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: w::BindingType::Buffer {
            ty: w::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
