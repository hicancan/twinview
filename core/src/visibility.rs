//! Compact queries against the last depth attachment, without a full-frame readback.
use anyhow::{bail, ensure, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::sync::{
    atomic::{AtomicBool, AtomicU8, Ordering},
    Arc,
};
use wgpu as w;

pub const MAX_VISIBILITY_POINTS: usize = 4096;
pub(crate) const SLOT_COUNT: usize = 2;
const WIDTH: u32 = 64;
const HEIGHT: u32 = MAX_VISIBILITY_POINTS as u32 / WIDTH;
const ROW: u32 = WIDTH * 4;
const FORMAT: w::TextureFormat = w::TextureFormat::Rgba8Unorm;
// A point anchored on modeled ground/a wall stays visible at the surface. Keep
// the bias in metres rather than clip depth, so it doesn't grow with distance.
const BIAS_M: f32 = 0.30;

#[derive(Clone, Copy)]
pub(crate) struct PresentedDepth {
    pub vp: Mat4,
    pub eye: Vec3,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Probe([f32; 4]);

impl PresentedDepth {
    fn probe(self, position: [f32; 3]) -> Probe {
        let p = Vec3::from_array(position);
        let clip = self.vp * p.extend(1.);
        if !clip.is_finite()
            || clip.w <= 0.
            || clip.z < 0.
            || clip.z > clip.w
            || clip.x < -clip.w
            || clip.x >= clip.w
            || clip.y > clip.w
            || clip.y <= -clip.w
        {
            return Probe([0.; 4]);
        }
        let pp = p + (self.eye - p).normalize_or_zero() * BIAS_M;
        let q = self.vp * pp.extend(1.);
        Probe([
            clip.x / clip.w * 0.5 + 0.5,
            0.5 - clip.y / clip.w * 0.5,
            if q.w > 0. { (q.z / q.w).max(0.) } else { 0. },
            1.,
        ])
    }
}

pub(crate) struct Visibility {
    layout: w::BindGroupLayout,
    pipeline: w::RenderPipeline,
    compare: w::Sampler,
    slots: [Arc<Slot>; SLOT_COUNT],
}
struct Slot {
    taken: AtomicBool,
    probes: w::Buffer,
    readback: w::Buffer,
    atlas: w::Texture,
    view: w::TextureView,
}

impl Slot {
    fn new(d: &w::Device) -> Self {
        let atlas = d.create_texture(&w::TextureDescriptor {
            label: Some("label visibility atlas"),
            size: w::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: FORMAT,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = atlas.create_view(&Default::default());
        Self {
            taken: AtomicBool::new(false),
            probes: d.create_buffer(&w::BufferDescriptor {
                label: Some("label visibility input"),
                size: (MAX_VISIBILITY_POINTS * std::mem::size_of::<Probe>()) as u64,
                usage: w::BufferUsages::VERTEX | w::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            readback: d.create_buffer(&w::BufferDescriptor {
                label: Some("label visibility readback"),
                size: u64::from(ROW * HEIGHT),
                usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }),
            atlas,
            view,
        }
    }
    fn release(&self) {
        self.readback.unmap();
        self.taken.store(false, Ordering::Release);
    }
}

// The GPU owns completion; native main loops call Device::poll(Maintain::Poll).
// Explicitly dropping a ticket cancels its mapping and returns the slot.
pub struct VisibilityQuery {
    count: usize,
    mapped_size: u64,
    slot: Option<Arc<Slot>>,
    mapped: Arc<AtomicU8>,
    immediate: Option<Vec<bool>>,
}
impl VisibilityQuery {
    pub(crate) fn absent(count: usize) -> Self {
        Self {
            count,
            mapped_size: 0,
            slot: None,
            mapped: Arc::new(AtomicU8::new(0)),
            immediate: Some(vec![false; count]),
        }
    }
    /// Nonblocking one-shot retrieval; `None` means pending or already read.
    pub fn try_take(&mut self) -> Result<Option<Vec<bool>>> {
        if let Some(value) = self.immediate.take() {
            return Ok(Some(value));
        }
        let state = self.mapped.load(Ordering::Acquire);
        if state == 0 {
            return Ok(None);
        }
        let Some(slot) = self.slot.take() else {
            return Ok(None);
        };
        if state == 2 {
            slot.release();
            bail!("visibility depth readback failed");
        }
        let result = {
            let read = slot.readback.slice(..self.mapped_size).get_mapped_range();
            read.chunks_exact(4)
                .take(self.count)
                .map(|p| p[0] > 127)
                .collect()
        };
        slot.release();
        Ok(Some(result))
    }
}
impl Drop for VisibilityQuery {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            slot.release();
        }
    }
}

impl Visibility {
    pub(crate) fn new(d: &w::Device) -> Self {
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("label visibility"),
            entries: &[
                w::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Depth,
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Sampler(w::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let compare = d.create_sampler(&w::SamplerDescriptor {
            label: Some("nearest label depth comparison"),
            // A probe at least as near as the scene passes: nearer is the larger reversed depth.
            compare: Some(crate::gpu::VIEW_DEPTH_COMPARE),
            mag_filter: w::FilterMode::Nearest,
            min_filter: w::FilterMode::Nearest,
            ..Default::default()
        });
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("label visibility shader"),
            source: w::ShaderSource::Wgsl(include_str!("visibility.wgsl").into()),
        });
        let pipeline_layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("label visibility"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("label visibility"),
            layout: Some(&pipeline_layout),
            vertex: w::VertexState {
                module: &module,
                entry_point: "vs",
                compilation_options: w::PipelineCompilationOptions::default(),
                buffers: &[w::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Probe>() as u64,
                    step_mode: w::VertexStepMode::Instance,
                    attributes: &w::vertex_attr_array![0 => Float32x4],
                }],
            },
            fragment: Some(w::FragmentState {
                module: &module,
                entry_point: "fs",
                compilation_options: w::PipelineCompilationOptions::default(),
                targets: &[Some(FORMAT.into())],
            }),
            primitive: w::PrimitiveState::default(),
            depth_stencil: None,
            multisample: w::MultisampleState::default(),
            multiview: None,
        });
        Self {
            layout,
            pipeline,
            compare,
            slots: std::array::from_fn(|_| Arc::new(Slot::new(d))),
        }
    }

    pub(crate) fn submit(
        &self,
        d: &w::Device,
        queue: &w::Queue,
        depth: &w::TextureView,
        frame: PresentedDepth,
        points: &[[f32; 3]],
    ) -> Result<VisibilityQuery> {
        let count = points.len();
        ensure!(
            (1..=MAX_VISIBILITY_POINTS).contains(&count),
            "invalid visibility batch size"
        );
        let slot = self
            .slots
            .iter()
            .find(|slot| {
                slot.taken
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
            })
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("both visibility readbacks are in flight"))?;
        let probes: Vec<_> = points.iter().map(|&p| frame.probe(p)).collect();
        queue.write_buffer(&slot.probes, 0, bytemuck::cast_slice(&probes));
        let rows = (count as u32).div_ceil(WIDTH);
        let group = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("sample last rendered depth"),
            layout: &self.layout,
            entries: &[
                w::BindGroupEntry {
                    binding: 0,
                    resource: w::BindingResource::TextureView(depth),
                },
                w::BindGroupEntry {
                    binding: 1,
                    resource: w::BindingResource::Sampler(&self.compare),
                },
            ],
        });
        let mut encoder = d.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("label visibility atlas"),
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &slot.view,
                    resolve_target: None,
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::BLACK),
                        store: w::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, slot.probes.slice(..));
            pass.draw(0..6, 0..count as u32);
        }
        encoder.copy_texture_to_buffer(
            slot.atlas.as_image_copy(),
            w::ImageCopyBuffer {
                buffer: &slot.readback,
                layout: w::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(ROW),
                    rows_per_image: Some(rows),
                },
            },
            w::Extent3d {
                width: WIDTH,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let mapped = Arc::new(AtomicU8::new(0));
        let state = Arc::clone(&mapped);
        let mapped_size = u64::from(ROW * rows);
        slot.readback
            .slice(..mapped_size)
            .map_async(w::MapMode::Read, move |result| {
                state.store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
            });
        Ok(VisibilityQuery {
            count,
            mapped_size,
            slot: Some(slot),
            mapped,
            immediate: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Camera;

    #[test]
    fn projection_agrees_with_wgpu_clip_and_metric_bias() {
        let eye = Vec3::new(0., -10., 3.);
        let target = Vec3::new(0., 5., 2.);
        let c = Camera::looking(eye, target, 1024, 600);
        let shot = PresentedDepth { vp: c.vp(), eye };
        let p = shot.probe(target.to_array()).0;
        assert!((p[0] - 0.5).abs() < 1.0e-5 && (p[1] - 0.5).abs() < 1.0e-5 && p[3] > 0.);
        let up = shot.probe((target + Vec3::Z).to_array()).0;
        assert!(up[1] < 0.5); // origin at the top left, like CSS
        let raw = c.vp() * target.extend(1.);
        // The metric bias moves the probe toward the eye: a larger reversed depth, still before the near plane.
        assert!(p[2] > raw.z / raw.w && p[2] < Camera::NEAR_DEPTH);
        for off in [
            [400., 5., 2.],
            [0., -24., 2.],
            [0., -9.9, 3.],
            [f32::NAN, 5., 2.],
        ] {
            assert_eq!(shot.probe(off).0[3], 0.);
        }
    }

    #[test]
    fn unavailable_depth_is_all_hidden_and_one_shot() {
        let mut q = VisibilityQuery::absent(3);
        assert_eq!(q.try_take().unwrap(), Some(vec![false; 3]));
        assert_eq!(q.try_take().unwrap(), None);
    }
}
