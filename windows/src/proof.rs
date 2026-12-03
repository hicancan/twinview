//! On-demand viewport readback for owned Windows acceptance runs.
use crate::{guard, Session};
use anyhow::{ensure, Result};
use std::slice;

impl Session {
    fn copy_viewport(&self, output: &mut [u8]) -> Result<()> {
        use wgpu as w;
        let (width, height) = (self.config.width, self.config.height);
        let (row, bgra) = (
            width * 4,
            matches!(
                self.config.format,
                w::TextureFormat::Bgra8Unorm | w::TextureFormat::Bgra8UnormSrgb
            ),
        );
        ensure!(
            bgra || matches!(
                self.config.format,
                w::TextureFormat::Rgba8Unorm | w::TextureFormat::Rgba8UnormSrgb
            ),
            "unsupported viewport capture format"
        );
        let stride =
            row.div_ceil(w::COPY_BYTES_PER_ROW_ALIGNMENT) * w::COPY_BYTES_PER_ROW_ALIGNMENT;
        let texture = self.gpu.device.create_texture(&w::TextureDescriptor {
            label: Some("map acceptance viewport"),
            size: w::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: self.config.format,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        self.gpu.draw(
            &texture.create_view(&Default::default()),
            &self.camera,
            self.light,
            self.started.elapsed().as_secs_f32(),
        );
        let buffer = self.gpu.device.create_buffer(&w::BufferDescriptor {
            label: Some("map acceptance readback"),
            size: u64::from(stride) * u64::from(height),
            usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encode = self.gpu.device.create_command_encoder(&Default::default());
        encode.copy_texture_to_buffer(
            texture.as_image_copy(),
            w::ImageCopyBuffer {
                buffer: &buffer,
                layout: w::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            texture.size(),
        );
        self.gpu.queue.submit([encode.finish()]);
        let (send, recv) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(w::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        self.gpu.device.poll(w::Maintain::Wait);
        recv.recv()??;
        let data = buffer.slice(..).get_mapped_range();
        for (source, target) in data
            .chunks_exact(stride as usize)
            .zip(output.chunks_exact_mut(row as usize))
        {
            target.copy_from_slice(&source[..row as usize]);
            if !bgra {
                for pixel in target.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
            }
        }
        Ok(())
    }
}

/// Return or copy a tightly packed top-down BGRA8 viewport; zero on error.
#[no_mangle]
pub unsafe extern "C" fn twinview_native_capture_bgra(
    handle: *mut Session,
    output: *mut u8,
    capacity: usize,
) -> usize {
    guard(0, || {
        let session = Session::from_handle(handle)?;
        let (width, height) = (
            session.config.width as usize,
            session.config.height as usize,
        );
        ensure!(
            width <= 2560 && height <= 1920 && session.frames != 0,
            "no bounded viewport available"
        );
        let size = width * height * 4;
        if !output.is_null() && capacity >= size {
            session.copy_viewport(slice::from_raw_parts_mut(output, size))?;
        }
        Ok(size)
    })
}
